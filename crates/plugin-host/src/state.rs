//! État d'un plugin dans son `Store`, et réalisation des interfaces de l'hôte.
//!
//! Les interfaces ne touchent jamais l'éditeur directement : elles lisent un instantané des
//! documents ([`Documents`]) et déposent leurs effets ([`Effect`]) dans une file, que
//! l'application applique après l'appel. Tout ce qui demande une permission est refusé tant que
//! le plugin ne l'a pas (`error::denied`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use wasmtime::ResourceLimiter;

use crate::permissions::{Effective, Permission};

use crate::bindings::cupride::plugin::types::{Error, Level, Position, Range};
use crate::bindings::cupride::plugin::{
    clipboard, commands, config, documents, files, log, packages, panels, types, ui,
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

/// Position (ligne, colonne à partir de 0, colonne en caractères).
pub type Point = (u32, u32);

/// Remplacement : plage (début, fin) et nouveau texte.
pub type TextEdit = ((Point, Point), String);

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
    /// Nouveau contenu d'un panneau du plugin.
    PanelContent {
        /// Plugin.
        plugin: String,
        /// Panneau.
        panel: u64,
        /// Lignes.
        lines: Vec<PanelLine>,
    },
    /// Ligne à choisir dans un panneau du plugin.
    PanelSelect {
        /// Plugin.
        plugin: String,
        /// Panneau.
        panel: u64,
        /// Valeur de la ligne.
        value: String,
    },
    /// Nouveau titre d'un panneau du plugin.
    PanelTitle {
        /// Plugin.
        plugin: String,
        /// Panneau.
        panel: u64,
        /// Titre.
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
    /// Exécuter cette ligne de commande de l'IDE (permission `commands`).
    Execute {
        /// Plugin.
        plugin: String,
        /// Ligne de commande.
        line: String,
    },
    /// Remplacements dans un document (permission `documents.write`), en une modification
    /// annulable, refusés si le document a changé depuis `revision`.
    Edit {
        /// Plugin.
        plugin: String,
        /// Document.
        document: u64,
        /// Révision sur laquelle les plages ont été calculées.
        revision: u64,
        /// Plages (ligne, colonne de début ; ligne, colonne de fin) et texte.
        edits: Vec<TextEdit>,
    },
    /// Ouvrir ce fichier dans l'éditeur (permission `documents.write`).
    Open {
        /// Plugin.
        plugin: String,
        /// Chemin.
        path: PathBuf,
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
    pub(crate) limits: Limiter,
    pub(crate) documents: Arc<Documents>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) permissions: Effective,
    /// Dossier du projet : base des chemins relatifs.
    pub(crate) project: Option<PathBuf>,
    pub(crate) clipboard: Option<SharedClipboard>,
    /// Panneaux du plugin ouverts dans l'IDE : seuls ceux-là peuvent être remplis.
    pub(crate) panels: std::collections::BTreeSet<u64>,
    /// Configuration de l'IDE : `section.option` → valeur TOML.
    pub(crate) config: Arc<std::collections::BTreeMap<String, String>>,
    /// Dossiers surveillés pour le plugin (`files.watch`).
    pub(crate) watches: Vec<PathBuf>,
    /// Paquets du registre.
    pub(crate) packages: Arc<Vec<PackageInfo>>,
    /// Statut Git du projet.
    pub(crate) git: Option<Arc<cupride_git::Snapshot>>,
}

/// Limite la mémoire d'un plugin et compte celle qu'il utilise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limiter {
    /// Mémoire maximale.
    pub(crate) max: usize,
    /// Mémoire linéaire allouée.
    pub(crate) used: usize,
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let total = self.used.saturating_sub(current).saturating_add(desired);
        if total > self.max {
            return Err(wasmtime::format_err!(
                "mémoire dépassée : {} Mio demandés, {} Mio permis",
                total >> 20,
                self.max >> 20
            ));
        }
        self.used = total;
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        if desired > 1_000_000 {
            return Err(wasmtime::format_err!(
                "table trop grande : {desired} éléments"
            ));
        }
        Ok(true)
    }

    fn instances(&self) -> usize {
        16
    }

    fn tables(&self) -> usize {
        16
    }

    fn memories(&self) -> usize {
        4
    }
}

/// Presse-papiers que l'application prête aux plugins.
pub trait ClipboardAccess: Send {
    /// Texte du presse-papiers.
    fn read(&mut self) -> Option<String>;
    /// Remplace le texte du presse-papiers.
    fn write(&mut self, text: String) -> Result<(), String>;
}

/// Presse-papiers partagé par les plugins.
pub type SharedClipboard = Arc<Mutex<Box<dyn ClipboardAccess>>>;

/// Lignes au plus dans un panneau de plugin.
const MAX_PANEL_LINES: usize = 100_000;

/// Couleur d'un morceau de texte : un rôle du thème.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Texte.
    Foreground,
    /// Texte secondaire.
    Muted,
    /// Accent.
    Accent,
    /// Information.
    Info,
    /// Avertissement.
    Warning,
    /// Erreur.
    Error,
}

/// Morceau de texte d'une ligne de panneau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelSpan {
    /// Texte.
    pub text: String,
    /// Couleur ; `None` : celle du texte.
    pub color: Option<Role>,
    /// Gras.
    pub bold: bool,
    /// Italique.
    pub italic: bool,
}

/// Ligne d'un panneau de plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelLine {
    /// Morceaux.
    pub spans: Vec<PanelSpan>,
    /// Valeur rendue au plugin quand la ligne est choisie ; `None` : pas sélectionnable.
    pub value: Option<String>,
    /// Retrait, en niveaux.
    pub indent: u32,
}

/// Taille maximale d'un fichier lu par un plugin.
const MAX_FILE: u64 = 16 << 20;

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

    /// Vérifie que le plugin a `permission`.
    fn require(&self, permission: &Permission) -> Result<(), Error> {
        if self.permissions.has(permission) {
            Ok(())
        } else {
            Err(self.denied(&permission.to_string()))
        }
    }

    /// Chemin réel d'un fichier que le plugin veut lire ou écrire, dans ses portées.
    fn file(&self, path: &str, write: bool) -> Result<PathBuf, Error> {
        let path = Path::new(path);
        let path = match (&self.project, path.is_absolute()) {
            (Some(project), false) => project.join(path),
            _ => path.to_path_buf(),
        };
        self.permissions.check_path(&path, write).map_err(|reason| {
            tracing::info!(plugin = %self.plugin, "accès refusé au plugin : {reason}");
            Error::Denied(format!("files ({reason})"))
        })
    }
}

use crate::manifest::valid_local_name;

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

    fn execute(&mut self, line: String) -> Result<String, Error> {
        self.require(&Permission::Commands)?;
        self.effects.push(Effect::Execute {
            plugin: self.plugin.clone(),
            line,
        });
        Ok(String::new())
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

    fn apply(&mut self, id: u64, revision: u64, edits: Vec<documents::Edit>) -> Result<u64, Error> {
        self.require(&Permission::DocumentsWrite)?;
        let current = self.document(id)?.revision;
        if current != revision {
            return Err(Error::Failed(format!(
                "document modifié entre-temps (révision {current}, attendue {revision})"
            )));
        }
        let point = |p: Position| (p.line, p.column);
        let mut edits: Vec<TextEdit> = edits
            .into_iter()
            .map(|e| ((point(e.range.start), point(e.range.end)), e.text))
            .collect();
        edits.sort_by_key(|((start, _), _)| *start);
        let overlapping = edits.windows(2).any(|w| w[0].0.1 > w[1].0.0)
            || edits.iter().any(|((start, end), _)| start > end);
        if overlapping {
            return Err(Error::Invalid(
                "plages qui se chevauchent ou inversées".to_owned(),
            ));
        }
        self.effects.push(Effect::Edit {
            plugin: self.plugin.clone(),
            document: id,
            revision,
            edits,
        });
        Ok(revision)
    }

    fn open(&mut self, path: String) -> Result<u64, Error> {
        self.require(&Permission::DocumentsWrite)?;
        let path = self.file(&path, false)?;
        self.effects.push(Effect::Open {
            plugin: self.plugin.clone(),
            path,
        });
        // Identifiant connu une fois le fichier ouvert : `documents.active`.
        Ok(0)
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

    fn set_content(&mut self, panel: u64, lines: Vec<panels::Line>) -> Result<(), Error> {
        if !self.panels.contains(&panel) {
            return Err(Error::NotFound(format!("panneau {panel}")));
        }
        if lines.len() > MAX_PANEL_LINES {
            return Err(Error::Invalid(format!(
                "trop de lignes ({}, au plus {MAX_PANEL_LINES})",
                lines.len()
            )));
        }
        let role = |c: types::ThemeColor| match c {
            types::ThemeColor::Foreground => Role::Foreground,
            types::ThemeColor::Muted => Role::Muted,
            types::ThemeColor::Accent => Role::Accent,
            types::ThemeColor::Info => Role::Info,
            types::ThemeColor::Warning => Role::Warning,
            types::ThemeColor::Error => Role::Error,
        };
        let lines = lines
            .into_iter()
            .map(|line| PanelLine {
                spans: line
                    .spans
                    .into_iter()
                    .map(|s| PanelSpan {
                        text: s.text,
                        color: s.color.map(role),
                        bold: s.bold,
                        italic: s.italic,
                    })
                    .collect(),
                value: line.value,
                indent: line.indent.min(64),
            })
            .collect();
        self.effects.push(Effect::PanelContent {
            plugin: self.plugin.clone(),
            panel,
            lines,
        });
        Ok(())
    }

    fn select(&mut self, panel: u64, value: String) -> Result<(), Error> {
        if !self.panels.contains(&panel) {
            return Err(Error::NotFound(format!("panneau {panel}")));
        }
        self.effects.push(Effect::PanelSelect {
            plugin: self.plugin.clone(),
            panel,
            value,
        });
        Ok(())
    }

    fn set_title(&mut self, panel: u64, title: String) -> Result<(), Error> {
        if !self.panels.contains(&panel) {
            return Err(Error::NotFound(format!("panneau {panel}")));
        }
        self.effects.push(Effect::PanelTitle {
            plugin: self.plugin.clone(),
            panel,
            title,
        });
        Ok(())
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

fn git_status(status: cupride_git::FileStatus) -> files::GitStatus {
    use cupride_git::FileStatus as S;
    match status {
        S::Untracked => files::GitStatus::Untracked,
        S::Added => files::GitStatus::Added,
        S::Modified => files::GitStatus::Modified,
        S::Deleted => files::GitStatus::Deleted,
        S::Conflicted => files::GitStatus::Conflicted,
    }
}

impl files::Host for HostState {
    fn read(&mut self, path: String) -> Result<String, Error> {
        let path = self.file(&path, false)?;
        let size = std::fs::metadata(&path)
            .map_err(|e| Error::Failed(e.to_string()))?
            .len();
        if size > MAX_FILE {
            return Err(Error::Failed(format!(
                "fichier trop gros pour un plugin ({size} octets)"
            )));
        }
        std::fs::read_to_string(&path).map_err(|e| Error::Failed(e.to_string()))
    }

    fn write(&mut self, path: String, contents: String) -> Result<(), Error> {
        let path = self.file(&path, true)?;
        std::fs::write(&path, contents).map_err(|e| Error::Failed(e.to_string()))
    }

    fn list_dir(&mut self, path: String) -> Result<Vec<files::Entry>, Error> {
        let path = self.file(&path, false)?;
        // Entrées que les règles d'exclusion (.gitignore, .ignore, exclusions de Git, dossiers
        // parents compris) laissent : les autres sont « ignorées ».
        let kept: std::collections::BTreeSet<PathBuf> = ignore::WalkBuilder::new(&path)
            .max_depth(Some(1))
            .hidden(false)
            .require_git(false)
            .build()
            .filter_map(Result::ok)
            .map(|e| e.into_path())
            .collect();
        let mut entries: Vec<files::Entry> = std::fs::read_dir(&path)
            .map_err(|e| Error::Failed(e.to_string()))?
            .filter_map(Result::ok)
            .map(|entry| {
                let directory = entry.file_type().is_ok_and(|t| t.is_dir());
                let path = entry.path();
                let git = self.git.as_deref().and_then(|snapshot| {
                    if directory {
                        snapshot.directory_status(&path)
                    } else {
                        snapshot.status(&path)
                    }
                });
                files::Entry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    directory,
                    ignored: !kept.contains(&path),
                    git: git.map(git_status),
                }
            })
            .collect();
        entries.sort_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    fn project(&mut self) -> Option<String> {
        self.project
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn watch(&mut self, directories: Vec<String>) -> Result<(), Error> {
        let mut watches = Vec::with_capacity(directories.len());
        for directory in directories.iter().take(4096) {
            watches.push(self.file(directory, false)?);
        }
        self.watches = watches;
        Ok(())
    }
}

/// Paquet du registre, tel que les plugins le voient.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageInfo {
    /// Nom.
    pub name: String,
    /// Dernière version.
    pub version: String,
    /// Type.
    pub kind: String,
    /// Description.
    pub description: String,
    /// Catégorie.
    pub category: String,
    /// Mots-clés.
    pub keywords: Vec<String>,
    /// Licence.
    pub license: String,
    /// Auteurs.
    pub authors: Vec<String>,
    /// Téléchargements.
    pub downloads: u64,
    /// Date de publication.
    pub published: String,
    /// Versions publiées, la plus récente d'abord.
    pub versions: Vec<String>,
    /// Dépendances.
    pub dependencies: Vec<String>,
    /// Permissions demandées.
    pub permissions: Vec<String>,
    /// Version installée.
    pub installed: Option<String>,
}

impl packages::Host for HostState {
    fn all(&mut self) -> Vec<packages::Entry> {
        self.packages
            .iter()
            .map(|p| packages::Entry {
                name: p.name.clone(),
                version: p.version.clone(),
                kind: p.kind.clone(),
                description: p.description.clone(),
                category: p.category.clone(),
                keywords: p.keywords.clone(),
                license: p.license.clone(),
                authors: p.authors.clone(),
                downloads: p.downloads,
                published: p.published.clone(),
                versions: p.versions.clone(),
                dependencies: p.dependencies.clone(),
                permissions: p.permissions.clone(),
                installed: p.installed.clone(),
            })
            .collect()
    }
}

impl config::Host for HostState {
    fn get(&mut self, section: String, key: String) -> Option<String> {
        self.config.get(&format!("{section}.{key}")).cloned()
    }
}

impl clipboard::Host for HostState {
    fn read_text(&mut self) -> Result<Option<String>, Error> {
        self.require(&Permission::Clipboard)?;
        let clipboard = self
            .clipboard
            .as_ref()
            .ok_or_else(|| Error::Failed("presse-papiers indisponible".to_owned()))?;
        Ok(clipboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .read())
    }

    fn write_text(&mut self, text: String) -> Result<(), Error> {
        self.require(&Permission::Clipboard)?;
        let clipboard = self
            .clipboard
            .as_ref()
            .ok_or_else(|| Error::Failed("presse-papiers indisponible".to_owned()))?;
        clipboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(text)
            .map_err(Error::Failed)
    }
}
