//! État d'un plugin dans son `Store`, et réalisation des interfaces de l'hôte.
//!
//! Les interfaces ne touchent jamais l'éditeur directement : elles lisent un instantané des
//! documents ([`Documents`]) et déposent leurs effets ([`Effect`]) dans une file, que
//! l'application applique après l'appel. Tout ce qui demande une permission est refusé tant que
//! le plugin ne l'a pas (`error::denied`).

use std::sync::Arc;

use wasmtime::StoreLimits;

use crate::bindings::cupride::plugin::types::{Error, Level, Position, Range};
use crate::bindings::cupride::plugin::{
    clipboard, commands, documents, files, log, panels, types, ui,
};

/// Document vu par les plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSnapshot {
    /// Identifiant.
    pub id: u64,
    /// Chemin du fichier.
    pub path: Option<String>,
    /// Nom affiché.
    pub name: String,
    /// Langage reconnu.
    pub language: Option<String>,
    /// Modifications non enregistrées.
    pub modified: bool,
    /// Révision du texte.
    pub revision: u64,
    /// Texte.
    pub text: Arc<str>,
    /// Sélections (principale d'abord) : (ligne, colonne) de début et de fin, à partir de 0.
    pub selections: Vec<((u32, u32), (u32, u32))>,
}

/// Instantané des documents ouverts, partagé par tous les plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Documents {
    /// Documents ouverts.
    pub documents: Vec<DocumentSnapshot>,
    /// Document actif.
    pub active: Option<u64>,
}

/// Commande enregistrée par un plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommand {
    /// Nom, sans le préfixe du plugin.
    pub name: String,
    /// Description.
    pub description: String,
    /// Arguments : nom, aide, obligatoire.
    pub arguments: Vec<(String, String, bool)>,
    /// Raccourci par défaut.
    pub default_keys: Option<String>,
}

/// Gravité d'une notification d'un plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    /// Information.
    Info,
    /// Avertissement.
    Warning,
    /// Erreur.
    Error,
}

impl From<Level> for NoticeLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::Info => Self::Info,
            Level::Warning => Self::Warning,
            Level::Error => Self::Error,
        }
    }
}

/// Ce qu'un plugin demande à l'IDE, appliqué après l'appel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Notification.
    Notify {
        /// Plugin.
        plugin: String,
        /// Gravité.
        level: NoticeLevel,
        /// Message.
        message: String,
    },
    /// Nouvelle commande `<plugin> <nom>`.
    RegisterCommand {
        /// Plugin.
        plugin: String,
        /// Commande.
        command: PluginCommand,
    },
    /// Nouveau type de panneau `<plugin>.<nom>`.
    RegisterPanel {
        /// Plugin.
        plugin: String,
        /// Nom, sans préfixe.
        name: String,
        /// Titre des onglets.
        title: String,
    },
    /// Élément `<plugin>.<id>` de la barre d'état (texte vide : retiré).
    Status {
        /// Plugin.
        plugin: String,
        /// Identifiant, sans préfixe.
        id: String,
        /// Texte.
        text: String,
    },
    /// Le plugin a été désactivé (planté, bloqué, trop gourmand, incompatible).
    Disabled {
        /// Plugin.
        plugin: String,
        /// Raison.
        reason: String,
    },
}

/// Données d'un plugin dans son `Store`.
pub(crate) struct HostState {
    pub(crate) plugin: String,
    pub(crate) limits: StoreLimits,
    pub(crate) documents: Arc<Documents>,
    pub(crate) effects: Vec<Effect>,
}

impl HostState {
    fn document(&self, id: u64) -> Result<&DocumentSnapshot, Error> {
        self.documents
            .documents
            .iter()
            .find(|d| d.id == id)
            .ok_or_else(|| Error::NotFound(format!("document {id}")))
    }

    /// Refus d'un accès que le plugin n'a pas le droit de faire.
    fn denied(&self, permission: &str) -> Error {
        tracing::info!(plugin = %self.plugin, permission, "accès refusé au plugin");
        Error::Denied(permission.to_owned())
    }
}

/// Nom donné par un plugin à une commande, un panneau, un élément : un identifiant simple.
fn valid_local_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 60
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn info(document: &DocumentSnapshot) -> documents::Info {
    documents::Info {
        id: document.id,
        path: document.path.clone(),
        name: document.name.clone(),
        language: document.language.clone(),
        modified: document.modified,
        revision: document.revision,
    }
}

impl types::Host for HostState {}

impl log::Host for HostState {
    fn write(&mut self, level: Level, message: String) {
        let plugin = &self.plugin;
        match level {
            Level::Info => tracing::info!(target: "cupride_plugins", %plugin, "{message}"),
            Level::Warning => tracing::warn!(target: "cupride_plugins", %plugin, "{message}"),
            Level::Error => tracing::error!(target: "cupride_plugins", %plugin, "{message}"),
        }
    }
}

impl commands::Host for HostState {
    fn register(&mut self, command: commands::Command) -> Result<(), Error> {
        if !valid_local_name(&command.name) {
            return Err(Error::Invalid(format!(
                "nom de commande invalide : « {} » (minuscules, chiffres et tirets)",
                command.name
            )));
        }
        self.effects.push(Effect::RegisterCommand {
            plugin: self.plugin.clone(),
            command: PluginCommand {
                name: command.name,
                description: command.description,
                arguments: command
                    .arguments
                    .into_iter()
                    .map(|a| (a.name, a.help, a.required))
                    .collect(),
                default_keys: command.default_keys,
            },
        });
        Ok(())
    }

    fn execute(&mut self, _line: String) -> Result<String, Error> {
        Err(self.denied("commands"))
    }
}

impl documents::Host for HostState {
    fn all(&mut self) -> Vec<documents::Info> {
        self.documents.documents.iter().map(info).collect()
    }

    fn active(&mut self) -> Option<documents::Info> {
        let id = self.documents.active?;
        self.document(id).ok().map(info)
    }

    fn text(&mut self, id: u64) -> Result<String, Error> {
        Ok(self.document(id)?.text.to_string())
    }

    fn lines(&mut self, id: u64, first: u32, count: u32) -> Result<Vec<String>, Error> {
        let document = self.document(id)?;
        Ok(document
            .text
            .lines()
            .skip(first as usize)
            .take(count as usize)
            .map(ToOwned::to_owned)
            .collect())
    }

    fn selections(&mut self, id: u64) -> Result<Vec<Range>, Error> {
        let position = |(line, column): (u32, u32)| Position { line, column };
        Ok(self
            .document(id)?
            .selections
            .iter()
            .map(|&(start, end)| Range {
                start: position(start),
                end: position(end),
            })
            .collect())
    }

    fn apply(
        &mut self,
        _id: u64,
        _revision: u64,
        _edits: Vec<documents::Edit>,
    ) -> Result<u64, Error> {
        Err(self.denied("documents.write"))
    }

    fn open(&mut self, _path: String) -> Result<u64, Error> {
        Err(self.denied("documents.write"))
    }
}

impl panels::Host for HostState {
    fn register(&mut self, kind: panels::Kind) -> Result<(), Error> {
        if !valid_local_name(&kind.name) {
            return Err(Error::Invalid(format!(
                "nom de panneau invalide : « {} »",
                kind.name
            )));
        }
        self.effects.push(Effect::RegisterPanel {
            plugin: self.plugin.clone(),
            name: kind.name,
            title: kind.title,
        });
        Ok(())
    }

    fn set_content(&mut self, panel: u64, _lines: Vec<panels::Line>) -> Result<(), Error> {
        Err(Error::NotFound(format!("panneau {panel}")))
    }

    fn set_title(&mut self, panel: u64, _title: String) -> Result<(), Error> {
        Err(Error::NotFound(format!("panneau {panel}")))
    }
}

impl ui::Host for HostState {
    fn notify(&mut self, level: Level, message: String) {
        self.effects.push(Effect::Notify {
            plugin: self.plugin.clone(),
            level: level.into(),
            message,
        });
    }

    fn set_status(&mut self, id: String, text: String) -> Result<(), Error> {
        if !valid_local_name(&id) {
            return Err(Error::Invalid(format!("identifiant invalide : « {id} »")));
        }
        self.effects.push(Effect::Status {
            plugin: self.plugin.clone(),
            id,
            text,
        });
        Ok(())
    }
}

impl files::Host for HostState {
    fn read(&mut self, _path: String) -> Result<String, Error> {
        Err(self.denied("files"))
    }

    fn write(&mut self, _path: String, _contents: String) -> Result<(), Error> {
        Err(self.denied("files"))
    }

    fn list_dir(&mut self, _path: String) -> Result<Vec<files::Entry>, Error> {
        Err(self.denied("files"))
    }
}

impl clipboard::Host for HostState {
    fn read_text(&mut self) -> Result<Option<String>, Error> {
        Err(self.denied("clipboard"))
    }

    fn write_text(&mut self, _text: String) -> Result<(), Error> {
        Err(self.denied("clipboard"))
    }
}
