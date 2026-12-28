//! Gestionnaire de paquets de CuprIDE.
//!
//! - [`PackageManifest`] : `package.toml`, un format pour tous les types de paquets
//!   ([`Kind`] : plugin, langage, thème, jeu de raccourcis), vérifié avec des erreurs qui
//!   nomment le champ en cause ([`ManifestError`]).

mod manifest;

pub use manifest::{
    FileSection, Kind, LanguageSection, MANIFEST_FILE, ManifestError, PackageManifest,
    ServerSection, valid_name,
};
