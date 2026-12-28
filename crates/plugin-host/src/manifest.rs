//! Manifeste d'un plugin : `plugin.toml`, dans le dossier du plugin.
//!
//! ```toml
//! name = "bonjour"          # minuscules, chiffres et tirets ; préfixe de ses commandes
//! version = "1.0.0"
//! api = "0.1.0"             # version de l'API des plugins pour laquelle il est construit
//! description = "Dit bonjour"
//! component = "plugin.wasm" # composant WebAssembly, relatif au dossier (par défaut)
//! ```

use std::path::{Path, PathBuf};

use cupride_plugin_api::ApiVersion;
use serde::Deserialize;

use crate::permissions::Permissions;

/// Nom du fichier du manifeste.
pub const MANIFEST_FILE: &str = "plugin.toml";

/// Manifeste lu et vérifié.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Nom du plugin.
    pub name: String,
    /// Version du plugin.
    pub version: String,
    /// Version de l'API des plugins pour laquelle il est construit.
    pub api: ApiVersion,
    /// Description.
    pub description: String,
    /// Composant WebAssembly (chemin absolu).
    pub component: PathBuf,
    /// Dossier du plugin.
    pub dir: PathBuf,
    /// Permissions déclarées.
    pub permissions: Permissions,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    name: String,
    version: String,
    api: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_component")]
    component: PathBuf,
    #[serde(default)]
    permissions: Permissions,
}

fn default_component() -> PathBuf {
    PathBuf::from("plugin.wasm")
}

/// Le nom d'un plugin sert de préfixe à ses commandes : minuscules, chiffres et tirets, une
/// lettre d'abord.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.ends_with('-')
        && name.len() <= 40
}

impl Manifest {
    /// Lit le manifeste du plugin du dossier `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(MANIFEST_FILE);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{} : {e}", path.display()))?;
        Self::parse(&text, dir).map_err(|e| format!("{} : {e}", path.display()))
    }

    /// Analyse un manifeste ; `dir` : dossier du plugin.
    pub fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.message().trim().to_owned())?;
        if !valid_name(&raw.name) {
            return Err(format!(
                "nom de plugin invalide : « {} » (minuscules, chiffres et tirets)",
                raw.name
            ));
        }
        let api = raw.api.parse::<ApiVersion>().map_err(|e| e.to_string())?;
        raw.permissions.validate()?;
        Ok(Self {
            name: raw.name,
            version: raw.version,
            api,
            description: raw.description,
            component: dir.join(raw.component),
            dir: dir.to_path_buf(),
            permissions: raw.permissions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifeste() {
        let manifest = Manifest::parse(
            "name = \"bonjour\"\nversion = \"1.0.0\"\napi = \"0.1.0\"\n",
            Path::new("/plugins/bonjour"),
        )
        .unwrap();
        assert_eq!(manifest.name, "bonjour");
        assert_eq!(manifest.api, ApiVersion::new(0, 1, 0));
        assert_eq!(
            manifest.component,
            Path::new("/plugins/bonjour/plugin.wasm")
        );
    }

    #[test]
    fn manifestes_invalides() {
        let dir = Path::new("/p");
        assert!(
            Manifest::parse(
                "name = \"Bonjour\"\nversion = \"1\"\napi = \"0.1.0\"\n",
                dir
            )
            .unwrap_err()
            .contains("nom de plugin invalide")
        );
        assert!(
            Manifest::parse("name = \"a\"\nversion = \"1\"\napi = \"0.1\"\n", dir)
                .unwrap_err()
                .contains("version d'API invalide")
        );
        assert!(Manifest::parse("name = \"a\"\nversion = \"1\"\n", dir).is_err());
        assert!(
            Manifest::parse(
                "name = \"a\"\nversion = \"1\"\napi = \"0.1.0\"\nx = 1\n",
                dir
            )
            .is_err()
        );
        assert!(valid_name("git-blame2"));
        for bad in ["", "-a", "a-", "2a", "a_b", "a b", "é"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
