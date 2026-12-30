//! Manifeste d'un plugin : `plugin.toml`, dans le dossier du plugin.
//!
//! ```toml
//! name = "bonjour"          # minuscules, chiffres et tirets ; préfixe de ses commandes
//! version = "1.0.0"
//! api = "0.2.0"             # version de l'API des plugins pour laquelle il est construit
//! description = "Dit bonjour"
//! component = "plugin.wasm" # composant WebAssembly, relatif au dossier (par défaut)
//! activation = ["language:Rust"]  # déclencheurs : "startup", "language:<Nom>"
//! events = ["saved"]        # événements reçus : opened, saved, closed, changed, focus-changed
//!
//! [[command]]               # commandes visibles avant le chargement ; les appeler le charge
//! name = "dire"
//! description = "Dit bonjour"
//! keys = "mod+shift+y"      # raccourci par défaut, remplaçable dans [keys]
//! arguments = [{ name = "nom", help = "Qui saluer", required = false }]
//!
//! [[panel]]                 # types de panneaux ; en ouvrir un le charge
//! name = "apercu"
//! title = "Aperçu"
//! ```

use std::path::{Path, PathBuf};

use cupride_plugin_api::ApiVersion;
use serde::Deserialize;

use crate::permissions::Permissions;
use crate::state::PluginCommand;

/// Ce qui charge un plugin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trigger {
    /// Lancement de l'IDE.
    Startup,
    /// Ouverture d'un document de ce langage (nom affiché : `Rust`, `Markdown`…).
    Language(String),
    /// Appel d'une commande du plugin.
    Command(String),
    /// Ouverture d'un panneau du plugin.
    Panel(String),
}

impl std::str::FromStr for Trigger {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.split_once(':') {
            None if text == "startup" => Ok(Self::Startup),
            Some(("language", name)) if !name.is_empty() => Ok(Self::Language(name.to_owned())),
            _ => Err(format!(
                "déclencheur inconnu : « {text} » (startup, language:<Nom>)"
            )),
        }
    }
}

/// Événements auxquels un plugin s'abonne.
pub const EVENTS: [&str; 8] = [
    "opened",
    "saved",
    "closed",
    "changed",
    "focus-changed",
    "files-changed",
    "reveal",
    "git-changed",
];

/// Type de panneau déclaré.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelDecl {
    /// Nom, sans préfixe.
    pub name: String,
    /// Titre des onglets.
    pub title: String,
    /// Touches transmises au plugin quand le panneau a le focus (`left`, `f2`, `delete`…).
    #[serde(default)]
    pub keys: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArgument {
    name: String,
    #[serde(default)]
    help: String,
    #[serde(default)]
    required: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    keys: Option<String>,
    #[serde(default)]
    arguments: Vec<RawArgument>,
}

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
    /// Déclencheurs du chargement (en plus des commandes et des panneaux).
    pub activation: Vec<Trigger>,
    /// Événements reçus par le plugin.
    pub events: Vec<String>,
    /// Commandes déclarées.
    pub commands: Vec<PluginCommand>,
    /// Types de panneaux déclarés.
    pub panels: Vec<PanelDecl>,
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
    #[serde(default)]
    activation: Vec<String>,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default, rename = "command")]
    commands: Vec<RawCommand>,
    #[serde(default, rename = "panel")]
    panels: Vec<PanelDecl>,
}

/// Nom donné par un plugin à une commande ou un panneau.
pub(crate) fn valid_local_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 60
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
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
        let activation = raw
            .activation
            .iter()
            .map(|t| t.parse())
            .collect::<Result<Vec<Trigger>, String>>()?;
        if let Some(event) = raw.events.iter().find(|e| !EVENTS.contains(&e.as_str())) {
            return Err(format!(
                "événement inconnu : « {event} » ({})",
                EVENTS.join(", ")
            ));
        }
        let mut commands = Vec::new();
        for command in raw.commands {
            if !valid_local_name(&command.name) {
                return Err(format!("nom de commande invalide : « {} »", command.name));
            }
            if commands
                .iter()
                .any(|c: &PluginCommand| c.name == command.name)
            {
                return Err(format!(
                    "commande déclarée deux fois : « {} »",
                    command.name
                ));
            }
            commands.push(PluginCommand {
                name: command.name,
                description: command.description,
                arguments: command
                    .arguments
                    .into_iter()
                    .map(|a| (a.name, a.help, a.required))
                    .collect(),
                default_keys: command.keys,
            });
        }
        if let Some(panel) = raw.panels.iter().find(|p| !valid_local_name(&p.name)) {
            return Err(format!("nom de panneau invalide : « {} »", panel.name));
        }
        Ok(Self {
            name: raw.name,
            version: raw.version,
            api,
            description: raw.description,
            component: dir.join(raw.component),
            dir: dir.to_path_buf(),
            permissions: raw.permissions,
            activation,
            events: raw.events,
            commands,
            panels: raw.panels,
        })
    }

    /// Le plugin est-il chargé par ce déclencheur ?
    pub fn triggered_by(&self, trigger: &Trigger) -> bool {
        match trigger {
            Trigger::Command(name) => self.commands.iter().any(|c| &c.name == name),
            Trigger::Panel(name) => self.panels.iter().any(|p| &p.name == name),
            other => self.activation.contains(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifeste() {
        let manifest = Manifest::parse(
            "name = \"bonjour\"\nversion = \"1.0.0\"\napi = \"0.2.0\"\n",
            Path::new("/plugins/bonjour"),
        )
        .unwrap();
        assert_eq!(manifest.name, "bonjour");
        assert_eq!(manifest.api, ApiVersion::new(0, 2, 0));
        assert_eq!(
            manifest.component,
            Path::new("/plugins/bonjour/plugin.wasm")
        );
    }

    #[test]
    fn declencheurs_commandes_et_panneaux() {
        let manifest = Manifest::parse(
            r#"name = "md"
version = "1.0.0"
api = "0.2.0"
activation = ["language:Markdown"]
events = ["saved"]

[[command]]
name = "apercu"
description = "Aperçu du document"
keys = "mod+k v"
arguments = [{ name = "theme", help = "Thème", required = false }]

[[panel]]
name = "apercu"
title = "Aperçu"
"#,
            Path::new("/p"),
        )
        .unwrap();
        assert!(manifest.triggered_by(&Trigger::Language("Markdown".to_owned())));
        assert!(!manifest.triggered_by(&Trigger::Language("Rust".to_owned())));
        assert!(!manifest.triggered_by(&Trigger::Startup));
        assert!(manifest.triggered_by(&Trigger::Command("apercu".to_owned())));
        assert!(manifest.triggered_by(&Trigger::Panel("apercu".to_owned())));
        assert_eq!(
            manifest.commands[0].default_keys.as_deref(),
            Some("mod+k v")
        );
        let base = "name = \"a\"\nversion = \"1\"\napi = \"0.2.0\"\n";
        for bad in [
            "activation = [\"toujours\"]\n",
            "events = [\"clic\"]\n",
            "[[command]]\nname = \"Dire\"\n",
            "[[command]]\nname = \"d\"\n[[command]]\nname = \"d\"\n",
            "[[panel]]\nname = \"x y\"\ntitle = \"t\"\n",
        ] {
            assert!(
                Manifest::parse(&format!("{base}{bad}"), Path::new("/p")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn manifestes_invalides() {
        let dir = Path::new("/p");
        assert!(
            Manifest::parse(
                "name = \"Bonjour\"\nversion = \"1\"\napi = \"0.2.0\"\n",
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
                "name = \"a\"\nversion = \"1\"\napi = \"0.2.0\"\nx = 1\n",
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
