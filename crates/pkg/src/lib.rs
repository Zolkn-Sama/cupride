//! Gestionnaire de paquets de CuprIDE.
//!
//! - [`PackageManifest`] : `package.toml`, un format pour tous les types de paquets
//!   ([`Kind`] : plugin, langage, thème, jeu de raccourcis), vérifié avec des erreurs qui
//!   nomment le champ en cause ([`ManifestError`]).
//! - [`Index`] : index du registre (dépôt Git lu en fichiers bruts), mis à jour de façon
//!   incrémentale ([`Index::update`]) et gardé en cache pour fonctionner hors ligne.

mod http;
mod install;
mod manager;
mod manifest;
mod registry;
mod resolve;
mod suggest;

pub use http::{HttpIndex, download, source};
pub use install::{
    AuthorKey, CURRENT_FILE, InstallError, Installed, Prepared, Store, pack, verify,
    verify_signature,
};
pub use manager::{Info, Manager, ManagerError, Plan, Planned, Withdrawn, parse_request};
pub use manifest::{
    FileSection, Kind, LanguageSection, MANIFEST_FILE, ManifestError, PackageManifest,
    ServerSection, valid_license, valid_name,
};
pub use registry::{
    CONFIG_FILE, Entry, Fetch, Index, KEYS_FILE, LocalIndex, PACKAGES_DIR, RegistryConfig,
    RegistryError, Release, SNAPSHOT_FILE, UpdateReport, sha256_hex, write_index,
};
pub use resolve::{LOCK_FILE, Lock, Locked, Resolution, ResolveError, resolve};
pub use suggest::{ProjectFiles, Suggestion, project_files, suggestions};
