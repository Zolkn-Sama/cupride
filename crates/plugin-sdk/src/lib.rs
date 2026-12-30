//! SDK des plugins de CuprIDE, en Rust.
//!
//! Un plugin réalise le trait [`Plugin`] et l'exporte avec [`plugin!`] ; il appelle l'IDE avec
//! les fonctions de ce crate ([`notify`], [`active_document`], [`register_command`]…), sans
//! manipuler le WIT de l'API.
//!
//! ```ignore
//! use cupride_plugin_sdk::{Plugin, notify};
//!
//! struct Bonjour;
//!
//! impl Plugin for Bonjour {
//!     fn command(name: &str, arguments: Vec<String>) -> Result<Option<String>, String> {
//!         match name {
//!             "dire" => Ok(Some(format!("Bonjour, {} !", arguments.join(" ")))),
//!             _ => Err(format!("commande inconnue : {name}")),
//!         }
//!     }
//! }
//!
//! cupride_plugin_sdk::plugin!(Bonjour);
//! ```
//!
//! Construction : `cargo build --release --target wasm32-unknown-unknown`, puis
//! `cupride-plugin-pack` pour en faire le composant `plugin.wasm` (voir `docs/plugins.md`).

/// Liaisons générées depuis le WIT de l'API, pour les besoins que le SDK ne couvre pas.
#[allow(
    missing_docs,
    missing_debug_implementations,
    unreachable_pub,
    unsafe_op_in_unsafe_fn,
    clippy::all
)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../plugin-api/wit",
        world: "plugin",
        pub_export_macro: true,
        export_macro_name: "__export_guest",
        default_bindings_module: "cupride_plugin_sdk::bindings",
    });
}

use bindings::cupride::plugin::{
    clipboard as wit_clipboard, commands, documents, log, panels, types, ui,
};

pub use bindings::cupride::plugin::types::Error;

/// Identifiant d'un document ouvert.
pub type DocumentId = u64;

/// Identifiant d'un panneau.
pub type PanelId = u64;

/// Événement de l'IDE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Document ouvert.
    Opened(DocumentId),
    /// Document enregistré.
    Saved(DocumentId),
    /// Document fermé.
    Closed(DocumentId),
    /// Texte d'un document changé.
    Changed(DocumentId),
    /// Document actif changé.
    FocusChanged(Option<DocumentId>),
    /// Fichiers ou dossiers surveillés ([`files::watch`]) changés.
    FilesChanged(Vec<String>),
    /// L'IDE demande de montrer ce fichier ou ce dossier.
    Reveal(String),
    /// Le statut Git du projet a changé : relire les entrées des dossiers affichés.
    GitChanged,
}

#[doc(hidden)]
pub fn __event(event: bindings::exports::cupride::plugin::guest::Event) -> Event {
    use bindings::exports::cupride::plugin::guest::Event as E;
    match event {
        E::Opened(id) => Event::Opened(id),
        E::Saved(id) => Event::Saved(id),
        E::Closed(id) => Event::Closed(id),
        E::Changed(id) => Event::Changed(id),
        E::FocusChanged(id) => Event::FocusChanged(id),
        E::FilesChanged(paths) => Event::FilesChanged(paths),
        E::Reveal(path) => Event::Reveal(path),
        E::GitChanged => Event::GitChanged,
    }
}

/// Ce qu'un plugin fait quand l'IDE l'appelle. Seule [`Plugin::command`] est obligatoire.
pub trait Plugin {
    /// Au chargement : enregistrer des commandes ou des panneaux en plus de ceux du manifeste.
    /// Une erreur désactive le plugin.
    fn activate(_api_version: &str) -> Result<(), String> {
        Ok(())
    }

    /// Une commande du plugin est exécutée ; le texte renvoyé est affiché.
    fn command(name: &str, arguments: Vec<String>) -> Result<Option<String>, String>;

    /// Un événement auquel le manifeste abonne le plugin (`events`).
    fn event(_event: Event) {}

    /// Un panneau du plugin s'ouvre : le remplir avec [`set_panel`].
    fn panel_opened(_panel: PanelId, _kind: &str) {}

    /// Une ligne sélectionnable d'un panneau du plugin est choisie : sa valeur.
    fn panel_activated(_panel: PanelId, _value: &str) {}

    /// Une touche déclarée par le panneau (`keys` de `[[panel]]`), avec la valeur de la ligne
    /// choisie.
    fn panel_key(_panel: PanelId, _key: &str, _value: Option<&str>) {}

    /// Avant le déchargement.
    fn deactivate() {}
}

/// Exporte le type qui réalise [`Plugin`] : à appeler une fois, à la racine du crate.
#[macro_export]
macro_rules! plugin {
    ($plugin:ty) => {
        #[doc(hidden)]
        struct __CuprideGuest;

        impl $crate::bindings::exports::cupride::plugin::guest::Guest for __CuprideGuest {
            fn activate(api_version: String) -> Result<(), String> {
                <$plugin as $crate::Plugin>::activate(&api_version)
            }

            fn run_command(name: String, arguments: Vec<String>) -> Result<Option<String>, String> {
                <$plugin as $crate::Plugin>::command(&name, arguments)
            }

            fn on_event(event: $crate::bindings::exports::cupride::plugin::guest::Event) {
                <$plugin as $crate::Plugin>::event($crate::__event(event))
            }

            fn panel_opened(panel: u64, kind: String) {
                <$plugin as $crate::Plugin>::panel_opened(panel, &kind)
            }

            fn panel_activated(panel: u64, value: String) {
                <$plugin as $crate::Plugin>::panel_activated(panel, &value)
            }

            fn panel_key(panel: u64, key: String, value: Option<String>) {
                <$plugin as $crate::Plugin>::panel_key(panel, &key, value.as_deref())
            }

            fn deactivate() {
                <$plugin as $crate::Plugin>::deactivate()
            }
        }

        // Exports au format du Component Model : seulement en WebAssembly (en natif, pour les
        // tests et l'analyse, ces noms ne sont pas valides pour l'éditeur de liens).
        #[cfg(target_arch = "wasm32")]
        $crate::bindings::__export_guest!(__CuprideGuest with_types_in $crate::bindings);

        /// En natif : les fonctions du plugin restent référencées (tests, analyse).
        #[cfg(not(target_arch = "wasm32"))]
        #[doc(hidden)]
        pub fn __cupride_plugin_entries() -> usize {
            use $crate::bindings::exports::cupride::plugin::guest::Guest as _;
            let entries: [usize; 7] = [
                __CuprideGuest::activate as fn(String) -> Result<(), String> as usize,
                __CuprideGuest::run_command
                    as fn(String, Vec<String>) -> Result<Option<String>, String>
                    as usize,
                __CuprideGuest::on_event
                    as fn($crate::bindings::exports::cupride::plugin::guest::Event)
                    as usize,
                __CuprideGuest::panel_opened as fn(u64, String) as usize,
                __CuprideGuest::panel_activated as fn(u64, String) as usize,
                __CuprideGuest::panel_key as fn(u64, String, Option<String>) as usize,
                __CuprideGuest::deactivate as fn() as usize,
            ];
            entries.len()
        }
    };
}

/// Notification d'information.
pub fn notify(message: &str) {
    ui::notify(types::Level::Info, message);
}

/// Notification d'avertissement.
pub fn warn(message: &str) {
    ui::notify(types::Level::Warning, message);
}

/// Notification d'erreur.
pub fn error(message: &str) {
    ui::notify(types::Level::Error, message);
}

/// Message dans le journal de l'IDE.
pub fn log(message: &str) {
    log::write(types::Level::Info, message);
}

/// Élément `<plugin>.<id>` de la barre d'état ; texte vide : retiré.
pub fn set_status(id: &str, text: &str) -> Result<(), Error> {
    ui::set_status(id, text)
}

/// Commande ajoutée à l'activation (en plus de celles du manifeste).
#[derive(Debug, Clone, Default)]
pub struct Command {
    name: String,
    description: String,
    arguments: Vec<commands::Argument>,
    keys: Option<String>,
}

impl Command {
    /// Commande `name`, décrite par `description`.
    pub fn new(name: &str, description: &str) -> Self {
        Self {
            name: name.to_owned(),
            description: description.to_owned(),
            ..Self::default()
        }
    }

    /// Avec un argument.
    pub fn argument(mut self, name: &str, help: &str, required: bool) -> Self {
        self.arguments.push(commands::Argument {
            name: name.to_owned(),
            help: help.to_owned(),
            required,
        });
        self
    }

    /// Avec un raccourci par défaut (`mod+shift+y`).
    pub fn keys(mut self, keys: &str) -> Self {
        self.keys = Some(keys.to_owned());
        self
    }
}

/// Enregistre une commande du plugin (`<plugin> <nom>`).
pub fn register_command(command: Command) -> Result<(), Error> {
    commands::register(&commands::Command {
        name: command.name,
        description: command.description,
        arguments: command.arguments,
        default_keys: command.keys,
    })
}

/// Exécute une ligne de commande de l'IDE, après l'appel en cours (permission `commands`).
pub fn execute(line: &str) -> Result<(), Error> {
    commands::execute(line).map(drop)
}

/// Document ouvert.
pub use documents::Info as Document;

/// Document actif.
pub fn active_document() -> Option<Document> {
    documents::active()
}

/// Documents ouverts.
pub fn documents() -> Vec<Document> {
    documents::all()
}

/// Texte complet d'un document.
pub fn text(document: DocumentId) -> Result<String, Error> {
    documents::text(document)
}

/// Remplace la plage (`start`, `end`) — (ligne, colonne) à partir de 0, colonnes en
/// caractères — par `text`, en une modification annulable (permission `documents.write`).
pub fn replace(
    document: &Document,
    start: (u32, u32),
    end: (u32, u32),
    text: &str,
) -> Result<(), Error> {
    let position = |(line, column): (u32, u32)| types::Position { line, column };
    documents::apply(
        document.id,
        document.revision,
        &[documents::Edit {
            range: types::Range {
                start: position(start),
                end: position(end),
            },
            text: text.to_owned(),
        }],
    )
    .map(drop)
}

/// Ouvre un fichier dans l'éditeur (permission `documents.write`, et portée `files`).
pub fn open(path: &str) -> Result<(), Error> {
    documents::open(path).map(drop)
}

/// Couleur d'un texte de panneau : un rôle du thème.
pub use types::ThemeColor as Color;

/// Ligne de panneau, construite morceau par morceau.
#[derive(Debug, Clone, Default)]
pub struct Line {
    spans: Vec<panels::Span>,
    value: Option<String>,
    indent: u32,
}

impl Line {
    /// Ligne vide.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ajoute du texte, de la couleur du texte.
    pub fn text(mut self, text: &str) -> Self {
        self.spans.push(panels::Span {
            text: text.to_owned(),
            color: None,
            bold: false,
            italic: false,
        });
        self
    }

    /// Ajoute du texte d'une couleur du thème.
    pub fn colored(mut self, text: &str, color: Color) -> Self {
        self.spans.push(panels::Span {
            text: text.to_owned(),
            color: Some(color),
            bold: false,
            italic: false,
        });
        self
    }

    /// Ajoute du texte en gras.
    pub fn bold(mut self, text: &str) -> Self {
        self.spans.push(panels::Span {
            text: text.to_owned(),
            color: None,
            bold: true,
            italic: false,
        });
        self
    }

    /// Rend la ligne sélectionnable : `value` est rendue à [`Plugin::panel_activated`].
    pub fn value(mut self, value: &str) -> Self {
        self.value = Some(value.to_owned());
        self
    }

    /// Retrait, en niveaux.
    pub fn indent(mut self, indent: u32) -> Self {
        self.indent = indent;
        self
    }
}

/// Remplace le contenu d'un panneau du plugin.
pub fn set_panel(panel: PanelId, lines: Vec<Line>) -> Result<(), Error> {
    let lines: Vec<panels::Line> = lines
        .into_iter()
        .map(|l| panels::Line {
            spans: l.spans,
            value: l.value,
            indent: l.indent,
        })
        .collect();
    panels::set_content(panel, &lines)
}

/// Choisit la ligne de valeur `value` d'un panneau du plugin et la montre.
pub fn select_line(panel: PanelId, value: &str) -> Result<(), Error> {
    panels::select(panel, value)
}

/// Paquet du registre (index en cache), à sa dernière version.
pub use bindings::cupride::plugin::packages::Entry as Package;

/// Paquets du registre, par nom (pour une bibliothèque de paquets).
pub fn packages() -> Vec<Package> {
    bindings::cupride::plugin::packages::all()
}

/// Valeur d'une option de la configuration de l'IDE, en texte TOML (`"dim"`, `true`, `4`).
pub fn config(section: &str, key: &str) -> Option<String> {
    bindings::cupride::plugin::config::get(section, key)
}

/// Change le titre d'un panneau du plugin.
pub fn set_panel_title(panel: PanelId, title: &str) -> Result<(), Error> {
    panels::set_title(panel, title)
}

/// Presse-papiers (permission `clipboard`).
pub mod clipboard {
    use super::{Error, wit_clipboard};

    /// Texte du presse-papiers.
    pub fn read() -> Result<Option<String>, Error> {
        wit_clipboard::read_text()
    }

    /// Remplace le texte du presse-papiers.
    pub fn write(text: &str) -> Result<(), Error> {
        wit_clipboard::write_text(text)
    }
}

/// Fichiers, dans les portées du plugin (permission `files`).
pub mod files {
    use super::Error;
    use crate::bindings::cupride::plugin::files as wit_files;

    /// Entrée d'un dossier.
    pub use wit_files::{Entry, GitStatus};

    /// Contenu d'un fichier.
    pub fn read(path: &str) -> Result<String, Error> {
        wit_files::read(path)
    }

    /// Écrit un fichier.
    pub fn write(path: &str, contents: &str) -> Result<(), Error> {
        wit_files::write(path, contents)
    }

    /// Entrées d'un dossier : dossiers d'abord, puis par nom ; `ignored` pour les entrées
    /// exclues par `.gitignore`.
    pub fn list(path: &str) -> Result<Vec<Entry>, Error> {
        wit_files::list_dir(path)
    }

    /// Dossier du projet ouvert.
    pub fn project() -> Option<String> {
        wit_files::project()
    }

    /// Surveille ces dossiers ; leurs changements arrivent en [`crate::Event::FilesChanged`].
    pub fn watch(directories: &[String]) -> Result<(), Error> {
        wit_files::watch(directories)
    }
}
