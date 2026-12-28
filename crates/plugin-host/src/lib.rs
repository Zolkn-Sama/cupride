//! Hôte des plugins de CuprIDE.
//!
//! - [`Manifest`] : `plugin.toml` d'un plugin (nom, version, version d'API, composant).
//! - [`PluginHost`] : charge les composants WebAssembly (`wasmtime`, Component Model), vérifie
//!   leur version d'API, et appelle leurs fonctions dans des limites de temps et de mémoire
//!   ([`Limits`]). Un plugin qui plante, se bloque ou dépasse ses limites est désactivé, avec
//!   un [`Effect::Disabled`] à notifier ; l'IDE continue.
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
mod state;

pub use host::{CallError, Limits, LoadError, PluginHost, PluginState};
pub use manifest::{MANIFEST_FILE, Manifest, valid_name};
pub use state::{DocumentSnapshot, Documents, Effect, NoticeLevel, PluginCommand};
