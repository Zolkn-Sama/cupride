//! Script d'initialisation de CuprIDE, en Lua 5.4 (`mlua`, Lua compilé avec l'IDE).
//!
//! Le fichier `init.lua`, à côté de `config.toml`, est facultatif. Il est exécuté au démarrage
//! et peut automatiser des habitudes sans écrire de plugin, par la table globale `cupride` :
//!
//! - `cupride.execute(ligne)` : exécute une commande de l'IDE ; renvoie son message (ou `nil`),
//!   et lève une erreur si la commande échoue ;
//! - `cupride.bind(touches, commande)` : ajoute un raccourci (ceux de `[keys]` restent
//!   prioritaires) ;
//! - `cupride.on(événement, fonction)` : appelle `fonction(document)` à chaque `opened`,
//!   `modified`, `saved`, `closed` ou `focus` ; `document` est une table `{ id, path, name,
//!   language }` (`path` absent pour un document sans fichier) ;
//! - `cupride.notify(message [, niveau])` : notification (`"info"`, `"warning"`, `"error"`).
//!
//! Une erreur du script, y compris une boucle sans fin (arrêtée après [`TIME_LIMIT`]), est
//! signalée et n'empêche jamais l'IDE de démarrer ni de fonctionner : les raccourcis et les
//! fonctions déjà déclarés restent.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cupride_core::command::CommandOutput;
use cupride_core::events::Event;
use cupride_core::notifications::Level;
use cupride_core::{DocumentId, Editor};
use mlua::{Function, HookTriggers, Lua, RegistryKey, Table, Value, VmState};

/// Nom du script, dans le dossier de la configuration.
pub const FILE_NAME: &str = "init.lua";

/// Durée maximale d'un appel au script (exécution du fichier, ou d'une fonction appelée sur un
/// événement).
pub const TIME_LIMIT: Duration = Duration::from_secs(2);

/// Événements auxquels le script peut s'abonner.
pub const EVENTS: [&str; 5] = ["opened", "modified", "saved", "closed", "focus"];

/// Ce que le script a déclaré.
#[derive(Default)]
struct Declared {
    bindings: Vec<(String, String)>,
    handlers: Vec<(String, RegistryKey)>,
}

/// Script chargé.
pub struct Script {
    lua: Lua,
    path: PathBuf,
    declared: Rc<RefCell<Declared>>,
    events: mpsc::Receiver<Event>,
}

impl std::fmt::Debug for Script {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let declared = self.declared.borrow();
        f.debug_struct("Script")
            .field("path", &self.path)
            .field("bindings", &declared.bindings)
            .field("handlers", &declared.handlers.len())
            .finish()
    }
}

impl Script {
    /// Exécute `path` s'il existe ; `None` sinon. Les erreurs sont notifiées dans `editor`.
    pub fn load(editor: &mut Editor, path: &Path) -> Option<Self> {
        let source = match std::fs::read_to_string(path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => {
                report(editor, path, &error.to_string());
                return None;
            }
        };
        let script = Self {
            lua: Lua::new(),
            path: path.to_path_buf(),
            declared: Rc::new(RefCell::new(Declared::default())),
            events: editor.events_mut().subscribe_channel(),
        };
        if let Err(error) = script.install() {
            report(editor, path, &error.to_string());
            return Some(script);
        }
        let name = path.display().to_string();
        let result = script.with_editor(editor, |lua| {
            lua.load(source.as_str())
                .set_name(format!("@{name}"))
                .exec()
        });
        if let Err(error) = result {
            report(editor, path, &error.to_string());
        }
        let bindings = script.declared.borrow().bindings.clone();
        for issue in editor.set_script_bindings(bindings) {
            report(editor, path, &issue.to_string());
        }
        tracing::info!(script = %path.display(), "script d'initialisation exécuté");
        Some(script)
    }

    /// Fichier du script.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Raccourcis déclarés par le script.
    pub fn bindings(&self) -> Vec<(String, String)> {
        self.declared.borrow().bindings.clone()
    }

    /// Appelle les fonctions du script abonnées aux événements arrivés depuis le dernier
    /// appel. Renvoie vrai si au moins une a été appelée.
    pub fn pump(&self, editor: &mut Editor) -> bool {
        let events: Vec<Event> = self.events.try_iter().collect();
        let mut called = false;
        for event in events {
            let (name, id) = match event {
                Event::DocumentOpened(id) => ("opened", Some(id)),
                Event::DocumentModified(id) => ("modified", Some(id)),
                Event::DocumentSaved(id) => ("saved", Some(id)),
                Event::DocumentClosed(id) => ("closed", Some(id)),
                Event::FocusChanged { to, .. } => ("focus", to),
            };
            let count = self
                .declared
                .borrow()
                .handlers
                .iter()
                .filter(|(n, _)| n == name)
                .count();
            for index in 0..count {
                called = true;
                let result = self.with_editor(editor, |lua| {
                    let function: Function = {
                        let declared = self.declared.borrow();
                        let (_, key) = declared
                            .handlers
                            .iter()
                            .filter(|(n, _)| n == name)
                            .nth(index)
                            .expect("compté juste avant");
                        lua.registry_value(key)?
                    };
                    let document = document_table(lua, id)?;
                    function.call::<()>(document)
                });
                if let Err(error) = result {
                    report(
                        editor,
                        &self.path,
                        &format!("événement « {name} » : {error}"),
                    );
                }
            }
        }
        called
    }

    /// Fonctions de `cupride` qui ne touchent pas à l'éditeur : `bind` et `on`.
    fn install(&self) -> mlua::Result<()> {
        let table = self.lua.create_table()?;
        let declared = Rc::clone(&self.declared);
        table.set(
            "bind",
            self.lua
                .create_function(move |_, (keys, command): (String, String)| {
                    declared.borrow_mut().bindings.push((keys, command));
                    Ok(())
                })?,
        )?;
        let declared = Rc::clone(&self.declared);
        table.set(
            "on",
            self.lua
                .create_function(move |lua, (event, function): (String, Function)| {
                    if !EVENTS.contains(&event.as_str()) {
                        return Err(mlua::Error::runtime(format!(
                            "événement inconnu « {event} » (connus : {})",
                            EVENTS.join(", ")
                        )));
                    }
                    let key = lua.create_registry_value(function)?;
                    declared.borrow_mut().handlers.push((event, key));
                    Ok(())
                })?,
        )?;
        table.set("events", EVENTS.to_vec())?;
        self.lua.globals().set("cupride", table)
    }

    /// Exécute `run` avec `cupride.execute` et `cupride.notify` branchées sur `editor`, en
    /// l'arrêtant au bout de [`TIME_LIMIT`].
    fn with_editor<R>(
        &self,
        editor: &mut Editor,
        run: impl FnOnce(&Lua) -> mlua::Result<R>,
    ) -> mlua::Result<R> {
        let deadline = Instant::now() + TIME_LIMIT;
        self.lua.set_hook(
            HookTriggers::new().every_nth_instruction(10_000),
            move |_, _| {
                if Instant::now() > deadline {
                    Err(mlua::Error::runtime(format!(
                        "script arrêté au bout de {} s (boucle sans fin ?)",
                        TIME_LIMIT.as_secs()
                    )))
                } else {
                    Ok(VmState::Continue)
                }
            },
        )?;
        let editor = RefCell::new(editor);
        let table: Table = self.lua.globals().get("cupride")?;
        let result = self.lua.scope(|scope| {
            table.set(
                "execute",
                scope.create_function(|_, line: String| {
                    let mut editor = editor
                        .try_borrow_mut()
                        .map_err(|_| mlua::Error::runtime("appel imbriqué de cupride.execute"))?;
                    match editor.execute(&line) {
                        Ok(CommandOutput::Message(message)) => Ok(Some(message)),
                        Ok(_) => Ok(None),
                        Err(error) => Err(mlua::Error::runtime(format!("{line} : {error}"))),
                    }
                })?,
            )?;
            table.set(
                "notify",
                scope.create_function(|_, (message, level): (String, Option<String>)| {
                    let level = match level.as_deref() {
                        None | Some("info") => Level::Info,
                        Some("warning") => Level::Warning,
                        Some("error") => Level::Error,
                        Some(other) => {
                            return Err(mlua::Error::runtime(format!(
                                "niveau inconnu « {other} » (info, warning, error)"
                            )));
                        }
                    };
                    let mut editor = editor
                        .try_borrow_mut()
                        .map_err(|_| mlua::Error::runtime("appel imbriqué de cupride.notify"))?;
                    editor.notify(level, message);
                    Ok(())
                })?,
            )?;
            // `document_table` a besoin de lire l'éditeur : il est rangé dans la table, le
            // temps de l'appel.
            let documents = self.lua.create_table()?;
            for (id, document) in editor.borrow().documents() {
                let info = self.lua.create_table()?;
                info.set("id", id_number(id))?;
                if let Some(path) = document.path() {
                    info.set("path", path.to_string_lossy().into_owned())?;
                }
                info.set("name", document.display_name())?;
                if let Some(language) = document.language() {
                    info.set("language", language)?;
                }
                documents.set(id_number(id), info)?;
            }
            self.lua
                .set_named_registry_value("cupride.documents", documents)?;
            run(&self.lua)
        });
        // Hors de l'appel, ces fonctions n'ont plus d'éditeur : elles disparaissent.
        table.set("execute", Value::Nil)?;
        table.set("notify", Value::Nil)?;
        self.lua.remove_hook();
        result
    }
}

/// Numéro d'un document, tel que le script le voit.
fn id_number(id: DocumentId) -> u64 {
    Editor::document_raw_id(id)
}

/// Table `{ id, path, name, language }` du document `id`, ou `nil`.
fn document_table(lua: &Lua, id: Option<DocumentId>) -> mlua::Result<Value> {
    let Some(id) = id else {
        return Ok(Value::Nil);
    };
    let documents: Table = lua.named_registry_value("cupride.documents")?;
    match documents.get::<Value>(id_number(id))? {
        Value::Nil => {
            let table = lua.create_table()?;
            table.set("id", id_number(id))?;
            Ok(Value::Table(table))
        }
        value => Ok(value),
    }
}

/// Signale une erreur du script : journal et notification.
fn report(editor: &mut Editor, path: &Path, message: &str) {
    let message = format!("{} : {message}", path.display());
    tracing::warn!("{message}");
    editor.notify(Level::Error, message);
}

#[cfg(test)]
mod tests;
