//! Plugins : découverts au lancement (manifestes seulement), chargés à leur premier
//! déclencheur, appelés pour leurs commandes et les événements de l'IDE ; leurs effets sont
//! appliqués après chaque appel.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use cupride_core::clipboard::{Clipboard, ClipboardKind};
use cupride_core::events::Event;
use cupride_core::notifications::Level;
use cupride_core::plugins::PluginCommandDecl;
use cupride_core::{DocumentId, Editor, PluginAction};
use cupride_plugin_host::{
    ClipboardAccess, DocumentSnapshot, Documents, Effect, Grants, Limits, NoticeLevel, PathVars,
    Permission, PluginCommand, PluginEvent, PluginHost, PluginState, Trigger,
};

use super::App;

/// Fichier des permissions accordées, dans le dossier `plugins/` des données.
const GRANTS_FILE: &str = "grants.toml";

/// Fichier des plugins désactivés par l'utilisateur, dans le dossier `plugins/` des données.
const STATE_FILE: &str = "state.toml";

/// Plugins désactivés, gardés entre les sessions.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct SavedState {
    #[serde(default)]
    disabled: BTreeSet<String>,
}

impl SavedState {
    fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &std::path::Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{} : {e}", path.display()))
    }
}

/// Presse-papiers du système prêté aux plugins.
struct PluginClipboard(Box<dyn Clipboard>);

impl ClipboardAccess for PluginClipboard {
    fn read(&mut self) -> Option<String> {
        self.0.get(ClipboardKind::Standard)
    }

    fn write(&mut self, text: String) -> Result<(), String> {
        self.0.set(ClipboardKind::Standard, text)
    }
}

/// Plugins de l'application.
pub(crate) struct Plugins {
    pub(super) host: PluginHost,
    /// Événements du noyau, transmis aux plugins.
    events: Option<Receiver<Event>>,
    /// Texte des documents déjà copié pour les plugins, par révision.
    texts: HashMap<DocumentId, (u64, Arc<str>)>,
    /// Langages déjà vus : leur déclencheur a été donné.
    languages: BTreeSet<String>,
    /// Raccourcis par défaut des plugins.
    bindings: Vec<(String, String)>,
    grants_path: Option<PathBuf>,
    state_path: Option<PathBuf>,
    state: SavedState,
    started: bool,
    /// Configuration déjà donnée aux plugins.
    config: Option<cupride_core::config::Config>,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugins")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl Plugins {
    pub(crate) fn new() -> Self {
        Self {
            host: PluginHost::new(Limits::default()),
            events: None,
            texts: HashMap::new(),
            languages: BTreeSet::new(),
            bindings: Vec::new(),
            grants_path: None,
            state_path: None,
            state: SavedState::default(),
            started: false,
            config: None,
        }
    }

    /// Instantané des documents ouverts ; le texte n'est recopié que s'il a changé.
    fn snapshot(&mut self, editor: &Editor) -> Documents {
        let mut documents = Vec::new();
        let mut seen = BTreeSet::new();
        for (id, document) in editor.documents() {
            seen.insert(id);
            let revision = document.revision();
            let text = match self.texts.get(&id) {
                Some((r, text)) if *r == revision => Arc::clone(text),
                _ => {
                    let text: Arc<str> = Arc::from(document.buffer().to_string());
                    self.texts.insert(id, (revision, Arc::clone(&text)));
                    text
                }
            };
            documents.push(DocumentSnapshot {
                id: Editor::document_raw_id(id),
                path: document.path().map(|p| p.to_string_lossy().into_owned()),
                name: document.display_name(),
                language: document.language().map(ToOwned::to_owned),
                modified: document.is_modified(),
                revision,
                text,
                selections: editor.plugin_selections(id),
            });
        }
        self.texts.retain(|id, _| seen.contains(id));
        Documents {
            documents,
            active: editor.active_id().map(Editor::document_raw_id),
        }
    }
}

/// Ce qu'un manifeste déclare : nom du plugin, commandes, panneaux (nom, titre).
type Declared = (
    String,
    Vec<PluginCommand>,
    Vec<(String, String, Vec<String>)>,
);

/// Commande du noyau pour une commande de plugin.
fn decl(command: &PluginCommand) -> PluginCommandDecl {
    PluginCommandDecl {
        name: command.name.clone(),
        description: command.description.clone(),
        arguments: command.arguments.clone(),
        default_keys: command.default_keys.clone(),
    }
}

impl App {
    /// Découvre les plugins installés (manifestes seulement), enregistre leurs commandes et
    /// leurs raccourcis, puis charge ceux qui se déclenchent au lancement.
    pub(super) fn start_plugins(&mut self) {
        if self.plugins.started || !self.editor.config().plugins.enabled {
            return;
        }
        self.plugins.started = true;
        let data = self.editor.data_dir().map(|d| d.join("plugins"));
        self.plugins.grants_path = data.as_ref().map(|d| d.join(GRANTS_FILE));
        self.plugins.state_path = data.as_ref().map(|d| d.join(STATE_FILE));
        if let Some(path) = &self.plugins.state_path {
            self.plugins.state = SavedState::load(path);
        }
        if let Some(path) = &self.plugins.grants_path {
            match Grants::load(path) {
                Ok(grants) => self.plugins.host.set_grants(grants),
                Err(error) => {
                    self.editor.notify(Level::Warning, error);
                }
            }
        }
        self.plugins.host.set_path_vars(PathVars {
            project: self.editor.project().map(ToOwned::to_owned),
            config: self
                .editor
                .config_path()
                .and_then(|p| p.parent())
                .map(ToOwned::to_owned),
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            plugin: None,
        });
        let clipboard: Box<dyn ClipboardAccess> = Box::new(PluginClipboard(
            crate::clipboard::SystemClipboard::new_or_memory(),
        ));
        self.plugins
            .host
            .set_clipboard(Arc::new(Mutex::new(clipboard)));
        let mut dirs: Vec<PathBuf> = data.into_iter().collect();
        dirs.extend(self.editor.config().plugins.paths.iter().cloned());
        for dir in dirs {
            let (installed, errors) = self.plugins.host.discover(&dir);
            if !installed.is_empty() {
                tracing::info!(dossier = %dir.display(), plugins = ?installed, "plugins installés");
            }
            for error in errors {
                self.editor.notify(Level::Warning, error.to_string());
            }
        }
        self.sync_plugin_config();
        // Plugins désactivés lors d'une session précédente : ils le restent.
        for name in self.plugins.state.disabled.clone() {
            self.plugins.host.disable_by_user(&name);
        }
        let manifests: Vec<Declared> = self
            .plugins
            .host
            .manifests()
            .map(|m| {
                let panels = m
                    .panels
                    .iter()
                    .map(|p| (p.name.clone(), p.title.clone(), p.keys.clone()))
                    .collect();
                (m.name.clone(), m.commands.clone(), panels)
            })
            .collect();
        for (plugin, commands, panels) in manifests {
            for command in commands {
                self.register_plugin_command(&plugin, &command);
            }
            for (name, title, keys) in panels {
                self.register_plugin_panel(&plugin, &name, &title);
                let kind = format!("{plugin}.{name}");
                self.plugin_panels.borrow_mut().set_kind_keys(&kind, keys);
            }
        }
        self.apply_plugin_bindings();
        self.plugins.events = Some(self.editor.events_mut().subscribe_channel());
        let documents = self.plugins.snapshot(&self.editor);
        self.plugins.host.set_documents(documents);
        self.plugins.host.trigger(&Trigger::Startup);
        self.apply_plugin_effects();
    }

    fn register_plugin_command(&mut self, plugin: &str, command: &PluginCommand) {
        if let Err(error) = self.editor.register_plugin_command(plugin, &decl(command)) {
            self.editor
                .notify(Level::Warning, format!("plugin « {plugin} » : {error}"));
            return;
        }
        if let Some(keys) = &command.default_keys {
            let line = format!("{plugin} {}", command.name);
            self.plugins.bindings.retain(|(_, l)| *l != line);
            self.plugins.bindings.push((keys.clone(), line));
        }
    }

    fn apply_plugin_bindings(&mut self) {
        self.apply_package_bindings();
    }

    /// Raccourcis par défaut des plugins, puis ceux des jeux de raccourcis installés ; ceux de
    /// l'utilisateur les remplacent.
    pub(super) fn apply_package_bindings(&mut self) {
        let mut bindings = self.plugins.bindings.clone();
        bindings.extend(self.packages.keymaps.iter().cloned());
        let issues = self.editor.set_plugin_bindings(bindings);
        for issue in issues {
            self.editor
                .notify(Level::Warning, format!("raccourci de plugin : {issue}"));
        }
    }

    /// Plugin installé par un paquet : installé dans l'hôte (chargé à son déclencheur), ses
    /// commandes, raccourcis et panneaux enregistrés.
    pub(super) fn load_package_plugin(&mut self, name: &str, dir: &std::path::Path) {
        if !self.plugins.started {
            self.editor.notify(
                Level::Warning,
                format!(
                    "plugin « {name} » installé ; les plugins sont désactivés ([plugins] enabled)"
                ),
            );
            return;
        }
        let manifest = match cupride_plugin_host::Manifest::load(dir) {
            Ok(manifest) => manifest,
            Err(error) => {
                self.editor.notify(Level::Error, error);
                return;
            }
        };
        let commands = manifest.commands.clone();
        let panels: Vec<(String, String, Vec<String>)> = manifest
            .panels
            .iter()
            .map(|p| (p.name.clone(), p.title.clone(), p.keys.clone()))
            .collect();
        if let Err(error) = self.plugins.host.install(manifest) {
            self.editor.notify(Level::Error, error.to_string());
            return;
        }
        for command in &commands {
            self.register_plugin_command(name, command);
        }
        for (panel, title, keys) in panels {
            self.register_plugin_panel(name, &panel, &title);
            let kind = format!("{name}.{panel}");
            self.plugin_panels.borrow_mut().set_kind_keys(&kind, keys);
        }
        // Déclencheurs déjà passés (lancement, langages ouverts) : donnés de nouveau.
        let documents = self.plugins.snapshot(&self.editor);
        self.plugins.host.set_documents(documents);
        self.plugins.host.trigger(&Trigger::Startup);
        for language in self.plugins.languages.clone() {
            self.plugins.host.trigger(&Trigger::Language(language));
        }
        self.apply_plugin_effects();
    }

    /// Plugin d'un paquet désinstallé ou remplacé : déchargé, ses commandes retirées.
    pub(super) fn unload_package_plugin(&mut self, name: &str) {
        self.plugins.host.unload(name);
        self.editor.unregister_plugin_commands(name);
        let prefix = format!("{name} ");
        self.plugins
            .bindings
            .retain(|(_, line)| !line.starts_with(&prefix));
    }

    /// Après chaque commande : événements du noyau transmis aux plugins abonnés, plugins des
    /// langages nouvellement ouverts chargés.
    pub(super) fn pump_plugins(&mut self) {
        if !self.plugins.started {
            return;
        }
        self.sync_plugin_config();
        let events: Vec<Event> = self
            .plugins
            .events
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        let languages: Vec<String> = self
            .editor
            .documents()
            .filter_map(|(_, d)| d.language())
            .filter(|l| !self.plugins.languages.contains(*l))
            .map(ToOwned::to_owned)
            .collect();
        if events.is_empty() && languages.is_empty() {
            return;
        }
        let documents = self.plugins.snapshot(&self.editor);
        self.plugins.host.set_documents(documents);
        for language in languages {
            self.plugins.languages.insert(language.clone());
            self.plugins.host.trigger(&Trigger::Language(language));
        }
        let raw = Editor::document_raw_id;
        for event in events {
            let event = match event {
                Event::DocumentOpened(id) => PluginEvent::Opened(raw(id)),
                Event::DocumentModified(id) => PluginEvent::Changed(raw(id)),
                Event::DocumentSaved(id) => PluginEvent::Saved(raw(id)),
                Event::DocumentClosed(id) => PluginEvent::Closed(raw(id)),
                Event::FocusChanged { to, .. } => PluginEvent::FocusChanged(to.map(raw)),
            };
            self.plugins.host.dispatch(&event);
        }
        self.apply_plugin_effects();
    }

    /// Configuration effective donnée aux plugins (`config.get`), après chaque changement.
    fn sync_plugin_config(&mut self) {
        if self.plugins.config.as_ref() == Some(self.editor.config()) {
            return;
        }
        self.plugins.config = Some(self.editor.config().clone());
        let user = self
            .editor
            .config_path()
            .and_then(|p| std::fs::read_to_string(p).ok());
        self.plugins
            .host
            .set_config(cupride_core::config::effective_values(user.as_deref()));
    }

    /// Montrer ce chemin : aux plugins abonnés à `reveal` (explorateur d'un plugin).
    pub(super) fn reveal_in_plugins(&mut self, path: &std::path::Path) {
        if !self.plugins.started {
            return;
        }
        self.plugins
            .host
            .dispatch(&PluginEvent::Reveal(path.to_path_buf()));
        self.apply_plugin_effects();
    }

    /// Commande d'un plugin : il est chargé s'il ne l'est pas, puis appelé.
    pub(super) fn run_plugin_command(&mut self, plugin: &str, command: &str, arguments: &[String]) {
        let documents = self.plugins.snapshot(&self.editor);
        self.plugins.host.set_documents(documents);
        match self.plugins.host.run_command(plugin, command, arguments) {
            Ok(Some(message)) => {
                self.editor.notify(Level::Info, message);
            }
            Ok(None) => {}
            Err(error) => {
                self.editor.notify(Level::Error, error.to_string());
            }
        }
        self.apply_plugin_effects();
    }

    /// Applique ce que les plugins ont demandé pendant leurs appels.
    fn apply_plugin_effects(&mut self) {
        let effects = self.plugins.host.take_effects();
        let mut bindings_changed = false;
        for effect in effects {
            match effect {
                Effect::Notify {
                    plugin,
                    level,
                    message,
                } => {
                    let level = match level {
                        NoticeLevel::Info => Level::Info,
                        NoticeLevel::Warning => Level::Warning,
                        NoticeLevel::Error => Level::Error,
                    };
                    self.editor.notify(level, format!("{plugin} : {message}"));
                }
                Effect::Execute { plugin, line } => {
                    if let Err(error) = self.editor.execute(&line) {
                        self.editor
                            .notify(Level::Error, format!("{plugin} : {line} : {error}"));
                    }
                }
                Effect::Edit {
                    plugin,
                    document,
                    revision,
                    edits,
                } => {
                    if let Err(error) = self.editor.apply_plugin_edits(document, revision, &edits) {
                        self.editor
                            .notify(Level::Error, format!("{plugin} : {error}"));
                    }
                }
                Effect::Open { plugin, path } => match self.editor.open(&path) {
                    Ok(id) => {
                        self.editor.show_document(id);
                    }
                    Err(error) => {
                        self.editor
                            .notify(Level::Error, format!("{plugin} : {error}"));
                    }
                },
                Effect::RegisterCommand { plugin, command } => {
                    self.register_plugin_command(&plugin, &command);
                    bindings_changed |= command.default_keys.is_some();
                }
                Effect::RegisterPanel { .. }
                | Effect::Status { .. }
                | Effect::PanelContent { .. }
                | Effect::PanelSelect { .. }
                | Effect::PanelTitle { .. } => {
                    self.apply_plugin_ui_effect(effect);
                }
                Effect::Disabled { plugin, reason } => {
                    self.editor.notify(
                        Level::Error,
                        format!("plugin « {plugin} » désactivé : {reason}"),
                    );
                }
            }
        }
        if bindings_changed {
            self.apply_plugin_bindings();
        }
        self.request_redraw();
    }

    /// Type de panneau `<plugin>.<nom>`, ouvert par `panel open <plugin>.<nom>`.
    fn register_plugin_panel(&mut self, plugin: &str, name: &str, title: &str) {
        let kind = format!("{plugin}.{name}");
        self.editor.register_panel_kind(kind.clone());
        self.plugin_panels.borrow_mut().set_kind_title(&kind, title);
    }

    /// Panneaux et barre d'état des plugins.
    fn apply_plugin_ui_effect(&mut self, effect: Effect) {
        match effect {
            Effect::RegisterPanel {
                plugin,
                name,
                title,
            } => self.register_plugin_panel(&plugin, &name, &title),
            Effect::PanelContent { panel, lines, .. } => {
                let lines = lines.into_iter().map(panel_line).collect();
                self.plugin_panels
                    .borrow_mut()
                    .set_content(cupride_core::layout::PanelId::new(panel), lines);
            }
            Effect::PanelSelect { panel, value, .. } => {
                self.plugin_panels
                    .borrow_mut()
                    .select(cupride_core::layout::PanelId::new(panel), value);
            }
            Effect::PanelTitle { panel, title, .. } => {
                self.plugin_panels
                    .borrow_mut()
                    .set_title(cupride_core::layout::PanelId::new(panel), title);
            }
            Effect::Status { plugin, id, text } => {
                self.editor
                    .set_plugin_status(&format!("{plugin}.{id}"), &text);
            }
            _ => {}
        }
    }

    /// Transmet aux plugins les panneaux ouverts et les lignes choisies ; oublie les panneaux
    /// fermés. Renvoie vrai s'il faut redessiner.
    pub(super) fn pump_plugin_panels(&mut self) -> bool {
        let workspace = self.editor.workspace();
        let closed = self
            .plugin_panels
            .borrow_mut()
            .retain(|panel| workspace.panel(panel).is_some());
        for panel in closed {
            self.plugins.host.panel_closed(panel.get());
        }
        let mut opened = self.plugin_panels.borrow_mut().take_opened();
        let mut activated = self.plugin_panels.borrow_mut().take_activated();
        let mut keys = self.plugin_panels.borrow_mut().take_keys();
        // Panneaux du débogueur : tenus par l'application, pas par un plugin.
        let debug = |kind: &str| kind.starts_with(cupride_core::debug::PANEL_PREFIX);
        let debug_opened = opened.iter().any(|(_, kind)| debug(kind));
        opened.retain(|(_, kind)| !debug(kind));
        let debug_activated: Vec<String> = activated
            .iter()
            .filter(|(_, kind, _)| debug(kind))
            .map(|(_, _, value)| value.clone())
            .collect();
        activated.retain(|(_, kind, _)| !debug(kind));
        let debug_keys: Vec<(String, Option<String>)> = keys
            .iter()
            .filter(|(_, kind, _, _)| debug(kind))
            .map(|(_, _, key, value)| (key.clone(), value.clone()))
            .collect();
        keys.retain(|(_, kind, _, _)| !debug(kind));
        let debug_events = debug_opened || !debug_activated.is_empty() || !debug_keys.is_empty();
        if debug_opened {
            self.refresh_debug_panels(true);
        }
        for value in debug_activated {
            self.debug_panel_activated(&value);
        }
        for (key, value) in debug_keys {
            self.debug_panel_key(&key, value.as_deref());
        }
        if opened.is_empty() && activated.is_empty() && keys.is_empty() {
            return debug_events;
        }
        let documents = self.plugins.snapshot(&self.editor);
        self.plugins.host.set_documents(documents);
        for (panel, kind) in opened {
            if let Some((plugin, name)) = kind.split_once('.')
                && let Err(error) = self.plugins.host.panel_opened(plugin, panel.get(), name)
            {
                self.editor.notify(Level::Error, error.to_string());
            }
        }
        for (panel, kind, key, value) in keys {
            if let Some((plugin, _)) = kind.split_once('.')
                && let Err(error) =
                    self.plugins
                        .host
                        .panel_key(plugin, panel.get(), &key, value.as_deref())
            {
                self.editor.notify(Level::Error, error.to_string());
            }
        }
        for (panel, kind, value) in activated {
            if let Some((plugin, _)) = kind.split_once('.')
                && let Err(error) = self
                    .plugins
                    .host
                    .panel_activated(plugin, panel.get(), &value)
            {
                self.editor.notify(Level::Error, error.to_string());
            }
        }
        self.apply_plugin_effects();
        true
    }

    /// Dossiers de développement ([plugins] paths) et de leurs plugins, surveillés.
    pub(super) fn plugin_watched_dirs(&self) -> Vec<PathBuf> {
        if !self.plugins.started {
            return Vec::new();
        }
        let roots = &self.editor.config().plugins.paths;
        let mut dirs: Vec<PathBuf> = roots.iter().filter(|d| d.is_dir()).cloned().collect();
        // Dossiers que les plugins surveillent (`files.watch`).
        dirs.extend(self.plugins.host.watched_dirs());
        dirs.extend(
            self.plugins
                .host
                .manifests()
                .filter(|m| roots.iter().any(|root| m.dir.starts_with(root)))
                .map(|m| m.dir.clone()),
        );
        dirs
    }

    /// Des fichiers ont changé : un plugin en développement dont le manifeste ou le composant
    /// a changé est rechargé ; un nouveau plugin est installé.
    /// Statut Git changé : les plugins voient le nouveau, et ceux qui le suivent sont prévenus.
    pub(super) fn plugin_git_changed(&mut self) {
        let snapshot = self.editor.git().snapshot().cloned();
        self.plugins.host.set_git(snapshot);
        if !self.plugins.started {
            return;
        }
        self.plugins.host.dispatch(&PluginEvent::GitChanged);
        self.apply_plugin_effects();
    }

    pub(super) fn plugin_files_changed(&mut self, changed: &[PathBuf]) {
        if !self.plugins.started {
            return;
        }
        let documents = self.plugins.snapshot(&self.editor);
        self.plugins.host.set_documents(documents);
        self.plugins
            .host
            .dispatch(&PluginEvent::FilesChanged(changed.to_vec()));
        self.apply_plugin_effects();
        let roots = self.editor.config().plugins.paths.clone();
        let touched: BTreeSet<String> = self
            .plugins
            .host
            .manifests()
            .filter(|m| roots.iter().any(|root| m.dir.starts_with(root)))
            .filter(|m| changed.iter().any(|p| p.starts_with(&m.dir)))
            .map(|m| m.name.clone())
            .collect();
        for name in touched {
            tracing::info!(plugin = %name, "plugin modifié sur le disque : rechargé");
            self.plugin_action(PluginAction::Reload(name));
        }
        if changed.iter().any(|p| {
            roots
                .iter()
                .any(|r| p.parent() == Some(r.as_path()) || p == r)
        }) {
            for root in &roots {
                let (installed, _) = self.plugins.host.discover(root);
                for plugin in installed {
                    let commands = self
                        .plugins
                        .host
                        .manifests()
                        .find(|m| m.name == plugin)
                        .map(|m| m.commands.clone())
                        .unwrap_or_default();
                    for command in &commands {
                        self.register_plugin_command(&plugin, command);
                    }
                    self.editor
                        .notify(Level::Info, format!("plugin « {plugin} » installé"));
                }
            }
            self.apply_plugin_bindings();
        }
    }

    /// `plugin …` : gestion des plugins installés.
    pub(super) fn plugin_action(&mut self, action: PluginAction) {
        let host = &mut self.plugins.host;
        let result: Result<String, String> = match action {
            PluginAction::List => {
                let lines: Vec<String> = host
                    .plugins()
                    .map(|(name, version, state, load_time)| {
                        let state = match state {
                            PluginState::Installed => "installé, pas encore chargé".to_owned(),
                            PluginState::Active => format!(
                                "actif, chargé en {} ms, {} Kio",
                                load_time.as_millis(),
                                host.memory(name) >> 10
                            ),
                            PluginState::Disabled(reason) => format!("désactivé : {reason}"),
                        };
                        format!("{name} {version} — {state}")
                    })
                    .collect();
                Ok(if lines.is_empty() {
                    "aucun plugin installé".to_owned()
                } else {
                    lines.join("\n")
                })
            }
            PluginAction::Permissions(name) => match host.permissions(&name) {
                None => Err(format!("plugin inconnu : « {name} »")),
                Some(list) if list.is_empty() => Ok(format!("{name} : aucune permission")),
                Some(list) => Ok(list
                    .iter()
                    .map(|(p, granted)| {
                        let mark = if *granted {
                            "accordée"
                        } else {
                            "non accordée"
                        };
                        format!("{p} ({}) : {mark}", p.describe())
                    })
                    .collect::<Vec<_>>()
                    .join("\n")),
            },
            PluginAction::Grant(name) => match host.grant_all(&name) {
                None => Err(format!("plugin inconnu : « {name} »")),
                Some(granted) => Ok(format!(
                    "{name} : {} permission(s) accordée(s)",
                    granted.len()
                )),
            },
            PluginAction::Revoke { plugin, permission } => match permission.parse::<Permission>() {
                Err(error) => Err(error),
                Ok(p) if host.revoke(&plugin, &p) => Ok(format!("{plugin} : {p} retirée")),
                Ok(p) => Err(format!("{plugin} n'a pas la permission {p}")),
            },
            PluginAction::Enable(name) => {
                self.plugins.state.disabled.remove(&name);
                if host.enable(&name) {
                    Ok(format!("{name} réactivé"))
                } else {
                    Err(format!("plugin inconnu : « {name} »"))
                }
            }
            PluginAction::Disable(name) => {
                if host.disable_by_user(&name) {
                    self.plugins.state.disabled.insert(name.clone());
                    Ok(format!("{name} désactivé"))
                } else {
                    Err(format!("plugin inconnu : « {name} »"))
                }
            }
            PluginAction::Reload(name) => match host.reload(&name) {
                Ok(manifest) => {
                    let commands = manifest.commands.clone();
                    self.editor.unregister_plugin_commands(&name);
                    for command in &commands {
                        self.register_plugin_command(&name, command);
                    }
                    self.apply_plugin_bindings();
                    Ok(format!("{name} rechargé"))
                }
                Err(error) => Err(error.to_string()),
            },
        };
        // Plugins désactivés et accords : gardés entre les sessions.
        if let Some(path) = &self.plugins.state_path
            && let Err(error) = self.plugins.state.save(path)
        {
            self.editor.notify(Level::Warning, error);
        }
        if let Some(path) = &self.plugins.grants_path
            && let Err(error) = self.plugins.host.grants().save(path)
        {
            self.editor.notify(Level::Warning, error);
        }
        match result {
            Ok(message) => self.editor.notify(Level::Info, message),
            Err(message) => self.editor.notify(Level::Error, message),
        };
        self.apply_plugin_effects();
    }
}

/// Ligne de panneau pour l'interface.
fn panel_line(line: cupride_plugin_host::PanelLine) -> cupride_ui::PanelLine {
    use cupride_plugin_host::Role;
    use cupride_ui::PanelColor;
    cupride_ui::PanelLine {
        spans: line
            .spans
            .into_iter()
            .map(|span| cupride_ui::PanelSpan {
                text: span.text,
                color: span.color.map(|c| match c {
                    Role::Foreground => PanelColor::Foreground,
                    Role::Muted => PanelColor::Muted,
                    Role::Accent => PanelColor::Accent,
                    Role::Info => PanelColor::Info,
                    Role::Warning => PanelColor::Warning,
                    Role::Error => PanelColor::Error,
                }),
                bold: span.bold,
                italic: span.italic,
            })
            .collect(),
        value: line.value,
        indent: line.indent,
    }
}
