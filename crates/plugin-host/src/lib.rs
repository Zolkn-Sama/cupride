//! Hôte des plugins de CuprIDE.
//!
//! - [`Manifest`] : `plugin.toml` d'un plugin (nom, version, version d'API, composant).
//! - [`PluginHost`] : charge les composants WebAssembly (`wasmtime`, Component Model), vérifie
//!   leur version d'API, et appelle leurs fonctions dans des limites de temps et de mémoire
//!   ([`Limits`]). Un plugin qui plante, se bloque ou dépasse ses limites est désactivé, avec
//!   un [`Effect::Disabled`] à notifier ; l'IDE continue.
//! - [`Permissions`] : ce que le manifeste déclare ; [`Grants`] : ce que l'utilisateur accorde.
//!   Un plugin n'a que l'intersection des deux, vérifiée à chaque accès.
//! - Les interfaces de l'hôte lisent un instantané des documents ([`Documents`]) et déposent
//!   leurs effets ([`Effect`]) dans une file : jamais d'accès direct à l'éditeur depuis un
//!   plugin.

mod bindings {
    wasmtime::component::bindgen!({
        path: "../plugin-api/wit",
        world: "plugin",
    });
}

mod host;
mod manifest;
mod permissions;
mod state;

pub use host::{CallError, Limits, LoadError, PluginEvent, PluginHost, PluginState};
pub use manifest::{EVENTS, MANIFEST_FILE, Manifest, PanelDecl, Trigger, valid_name};
pub use permissions::{
    DocumentsAccess, Effective, FileScope, Grants, PathVars, Permission, Permissions,
};
pub use state::{
    ClipboardAccess, DocumentSnapshot, Documents, Effect, NoticeLevel, PackageInfo, PanelLine,
    PanelSpan, PluginCommand, Point, Role, SharedClipboard, TextEdit,
};
