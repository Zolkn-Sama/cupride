//! Permissions des plugins : déclarées dans le manifeste, accordées par l'utilisateur,
//! vérifiées par l'hôte à chaque accès.
//!
//! ```toml
//! [permissions]
//! documents = "write"        # "read" (défaut) : lire ; "write" : modifier et ouvrir
//! commands = true            # exécuter des commandes de l'IDE
//! clipboard = true           # lire et remplacer le presse-papiers
//! network = false            # accès au réseau
//! process = false            # lancer des programmes
//! files = [
//!     { path = "${project}" },                        # lecture du projet
//!     { path = "${config}/snippets", write = true },  # lecture et écriture
//! ]
//! ```
//!
//! Un plugin n'a que ce qui est **déclaré et accordé** : l'utilisateur valide les permissions
//! à l'installation ([`Grants`]), et peut en retirer ensuite. L'API 0.1 ne donne aucun accès au
//! réseau ni aux processus : déclarés, ils restent refusés.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Accès aux documents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentsAccess {
    /// Lire le texte, les sélections.
    #[default]
    Read,
    /// Aussi modifier et ouvrir.
    Write,
}

/// Portée de fichiers déclarée.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileScope {
    /// Dossier (ou fichier), avec `${project}`, `${config}`, `${home}`, `${plugin}`.
    pub path: String,
    /// Écriture permise (sinon lecture seule).
    #[serde(default)]
    pub write: bool,
}

/// Permissions déclarées dans le manifeste.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// Accès aux documents.
    #[serde(default)]
    pub documents: DocumentsAccess,
    /// Exécuter des commandes de l'IDE.
    #[serde(default)]
    pub commands: bool,
    /// Presse-papiers.
    #[serde(default)]
    pub clipboard: bool,
    /// Réseau.
    #[serde(default)]
    pub network: bool,
    /// Lancer des programmes.
    #[serde(default)]
    pub process: bool,
    /// Fichiers, par portée.
    #[serde(default)]
    pub files: Vec<FileScope>,
}

/// Une permission, telle qu'elle est accordée ou retirée.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    /// Modifier et ouvrir des documents.
    DocumentsWrite,
    /// Exécuter des commandes de l'IDE.
    Commands,
    /// Presse-papiers.
    Clipboard,
    /// Réseau.
    Network,
    /// Processus.
    Process,
    /// Lire (et écrire si `write`) dans une portée.
    Files {
        /// Portée, telle qu'écrite dans le manifeste.
        path: String,
        /// Écriture.
        write: bool,
    },
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DocumentsWrite => f.write_str("documents.write"),
            Self::Commands => f.write_str("commands"),
            Self::Clipboard => f.write_str("clipboard"),
            Self::Network => f.write_str("network"),
            Self::Process => f.write_str("process"),
            Self::Files { path, write: false } => write!(f, "files:{path}"),
            Self::Files { path, write: true } => write!(f, "files+write:{path}"),
        }
    }
}

impl std::str::FromStr for Permission {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(match text {
            "documents.write" => Self::DocumentsWrite,
            "commands" => Self::Commands,
            "clipboard" => Self::Clipboard,
            "network" => Self::Network,
            "process" => Self::Process,
            _ => {
                if let Some(path) = text.strip_prefix("files+write:") {
                    Self::Files {
                        path: path.to_owned(),
                        write: true,
                    }
                } else if let Some(path) = text.strip_prefix("files:") {
                    Self::Files {
                        path: path.to_owned(),
                        write: false,
                    }
                } else {
                    return Err(format!("permission inconnue : « {text} »"));
                }
            }
        })
    }
}

impl Permission {
    /// Explication pour l'utilisateur, à la validation.
    pub fn describe(&self) -> String {
        match self {
            Self::DocumentsWrite => "modifier et ouvrir des documents".to_owned(),
            Self::Commands => "exécuter des commandes de l'IDE".to_owned(),
            Self::Clipboard => "lire et remplacer le presse-papiers".to_owned(),
            Self::Network => "accéder au réseau".to_owned(),
            Self::Process => "lancer des programmes".to_owned(),
            Self::Files { path, write: false } => format!("lire les fichiers de {path}"),
            Self::Files { path, write: true } => {
                format!("lire et modifier les fichiers de {path}")
            }
        }
    }
}

impl Permissions {
    /// Permissions déclarées, une par une (la lecture des documents est toujours permise).
    pub fn declared(&self) -> BTreeSet<Permission> {
        let mut set = BTreeSet::new();
        if self.documents == DocumentsAccess::Write {
            set.insert(Permission::DocumentsWrite);
        }
        for (on, permission) in [
            (self.commands, Permission::Commands),
            (self.clipboard, Permission::Clipboard),
            (self.network, Permission::Network),
            (self.process, Permission::Process),
        ] {
            if on {
                set.insert(permission);
            }
        }
        for scope in &self.files {
            set.insert(Permission::Files {
                path: scope.path.clone(),
                write: scope.write,
            });
        }
        set
    }

    /// Portées mal écrites : variable inconnue, chemin relatif.
    pub fn validate(&self) -> Result<(), String> {
        for scope in &self.files {
            let path = &scope.path;
            let rest = path
                .strip_prefix("${project}")
                .or_else(|| path.strip_prefix("${config}"))
                .or_else(|| path.strip_prefix("${home}"))
                .or_else(|| path.strip_prefix("${plugin}"));
            match rest {
                Some(rest) if rest.contains("${") => {
                    return Err(format!("portée de fichiers invalide : « {path} »"));
                }
                Some(_) => {}
                None if path.contains("${") => {
                    return Err(format!(
                        "variable inconnue dans « {path} » (${{project}}, ${{config}}, ${{home}}, ${{plugin}})"
                    ));
                }
                None if !Path::new(path).is_absolute() => {
                    return Err(format!(
                        "portée de fichiers relative : « {path} » (commencer par ${{project}}, ${{home}}… ou un chemin absolu)"
                    ));
                }
                None => {}
            }
        }
        Ok(())
    }
}

/// Dossiers que désignent les variables des portées.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathVars {
    /// `${project}` : projet ouvert.
    pub project: Option<PathBuf>,
    /// `${config}` : configuration de CuprIDE.
    pub config: Option<PathBuf>,
    /// `${home}` : dossier personnel.
    pub home: Option<PathBuf>,
    /// `${plugin}` : dossier du plugin.
    pub plugin: Option<PathBuf>,
}

impl PathVars {
    /// Chemin d'une portée, variables remplacées ; `None` si la variable n'est pas définie.
    fn expand(&self, scope: &str) -> Option<PathBuf> {
        for (name, value) in [
            ("${project}", &self.project),
            ("${config}", &self.config),
            ("${home}", &self.home),
            ("${plugin}", &self.plugin),
        ] {
            if let Some(rest) = scope.strip_prefix(name) {
                let base = value.as_ref()?;
                let rest = rest.trim_start_matches(['/', '\\']);
                return Some(if rest.is_empty() {
                    base.clone()
                } else {
                    base.join(rest)
                });
            }
        }
        Some(PathBuf::from(scope))
    }
}

/// Droits effectifs d'un plugin : déclarés et accordés, portées résolues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effective {
    granted: BTreeSet<Permission>,
    /// Portées : dossier résolu (liens suivis) et écriture.
    scopes: Vec<(PathBuf, bool)>,
}

impl Effective {
    /// Droits de ce qui est déclaré dans `declared` et accordé dans `granted`.
    pub fn new(declared: &Permissions, granted: &BTreeSet<Permission>, vars: &PathVars) -> Self {
        let granted: BTreeSet<Permission> =
            declared.declared().intersection(granted).cloned().collect();
        let mut scopes = Vec::new();
        for permission in &granted {
            if let Permission::Files { path, write } = permission
                && let Some(dir) = vars.expand(path)
            {
                // Chemin réel : un lien ou `..` dans la portée ne l'élargit pas.
                let dir = dir.canonicalize().unwrap_or_else(|_| normalize(&dir));
                scopes.push((dir, *write));
            }
        }
        // Le plugin lit toujours son propre dossier.
        if let Some(own) = &vars.plugin {
            scopes.push((own.canonicalize().unwrap_or_else(|_| normalize(own)), false));
        }
        Self { granted, scopes }
    }

    /// Le plugin a-t-il cette permission ?
    pub fn has(&self, permission: &Permission) -> bool {
        self.granted.contains(permission)
    }

    /// Permissions effectives.
    pub fn granted(&self) -> &BTreeSet<Permission> {
        &self.granted
    }

    /// Chemin réel de `path` si le plugin peut le lire (ou l'écrire, si `write`) ; sinon
    /// l'explication du refus. Un fichier à créer est vérifié par son dossier.
    pub fn check_path(&self, path: &Path, write: bool) -> Result<PathBuf, String> {
        if !path.is_absolute() {
            return Err(format!("chemin relatif : « {} »", path.display()));
        }
        let real = match path.canonicalize() {
            Ok(real) => real,
            Err(_) if write => {
                let parent = path.parent().ok_or("chemin sans dossier")?;
                let name = path.file_name().ok_or("chemin sans nom de fichier")?;
                parent
                    .canonicalize()
                    .map_err(|e| format!("{} : {e}", parent.display()))?
                    .join(name)
            }
            Err(error) => return Err(format!("{} : {error}", path.display())),
        };
        let allowed = self
            .scopes
            .iter()
            .any(|(scope, can_write)| real.starts_with(scope) && (!write || *can_write));
        if allowed {
            Ok(real)
        } else if write {
            Err(format!("écriture hors de la portée : {}", path.display()))
        } else {
            Err(format!("lecture hors de la portée : {}", path.display()))
        }
    }
}

/// Retire `.` et `..` d'un chemin, sans accès au disque.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Permissions accordées par l'utilisateur, par plugin (`plugins/grants.toml` du dossier de
/// données).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    #[serde(flatten)]
    plugins: BTreeMap<String, Vec<String>>,
}

impl Grants {
    /// Lit les accords ; fichier absent : aucun.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{} : {e}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{} : {error}", path.display())),
        }
    }

    /// Enregistre les accords.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{} : {e}", path.display()))
    }

    /// Permissions accordées au plugin `plugin`.
    pub fn of(&self, plugin: &str) -> BTreeSet<Permission> {
        self.plugins
            .get(plugin)
            .into_iter()
            .flatten()
            .filter_map(|p| p.parse().ok())
            .collect()
    }

    /// Accorde au plugin `plugin` les permissions `permissions` (à l'installation : toutes
    /// celles de son manifeste, validées par l'utilisateur).
    pub fn grant(&mut self, plugin: &str, permissions: impl IntoIterator<Item = Permission>) {
        let mut set = self.of(plugin);
        set.extend(permissions);
        self.plugins.insert(
            plugin.to_owned(),
            set.iter().map(ToString::to_string).collect(),
        );
    }

    /// Retire au plugin `plugin` la permission `permission` ; faux s'il ne l'avait pas.
    pub fn revoke(&mut self, plugin: &str, permission: &Permission) -> bool {
        let mut set = self.of(plugin);
        let removed = set.remove(permission);
        self.plugins.insert(
            plugin.to_owned(),
            set.iter().map(ToString::to_string).collect(),
        );
        removed
    }

    /// Oublie le plugin (désinstallé).
    pub fn forget(&mut self, plugin: &str) {
        self.plugins.remove(plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permissions(text: &str) -> Permissions {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn permissions_declarees() {
        let p = permissions(
            "documents = \"write\"\nclipboard = true\nfiles = [{ path = \"${project}\" }, { path = \"${config}/s\", write = true }]\n",
        );
        p.validate().unwrap();
        let declared: Vec<String> = p.declared().iter().map(ToString::to_string).collect();
        assert_eq!(
            declared,
            [
                "documents.write",
                "clipboard",
                "files+write:${config}/s",
                "files:${project}"
            ]
        );
        for text in &declared {
            assert_eq!(&text.parse::<Permission>().unwrap().to_string(), text);
        }
        assert!("tout".parse::<Permission>().is_err());
        assert!(Permissions::default().declared().is_empty());
    }

    #[test]
    fn portees_invalides() {
        let bad = |path: &str| {
            Permissions {
                files: vec![FileScope {
                    path: path.to_owned(),
                    write: false,
                }],
                ..Permissions::default()
            }
            .validate()
            .is_err()
        };
        assert!(bad("${inconnu}/x"));
        assert!(bad("relatif/x"));
        assert!(bad("${project}/${home}"));
        assert!(!bad("${home}/.notes"));
        let absolute = if cfg!(windows) { r"C:\outils" } else { "/tmp" };
        assert!(!bad(absolute));
    }

    #[test]
    fn seul_ce_qui_est_declare_et_accorde() {
        let declared = permissions("clipboard = true\ncommands = true\n");
        let granted: BTreeSet<Permission> = [Permission::Clipboard, Permission::Network].into();
        let effective = Effective::new(&declared, &granted, &PathVars::default());
        assert!(effective.has(&Permission::Clipboard));
        assert!(
            !effective.has(&Permission::Commands),
            "déclarée, non accordée"
        );
        assert!(
            !effective.has(&Permission::Network),
            "accordée, non déclarée"
        );
    }

    #[test]
    fn portees_des_fichiers() {
        let root = std::env::temp_dir().join("cupride-permissions");
        let project = root.join("projet");
        let secret = root.join("secret");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::write(project.join("src/a.rs"), "a").unwrap();
        std::fs::write(secret.join("cle"), "x").unwrap();
        let declared = permissions("files = [{ path = \"${project}\" }]\n");
        let vars = PathVars {
            project: Some(project.clone()),
            ..PathVars::default()
        };
        let effective = Effective::new(&declared, &declared.declared(), &vars);
        assert!(
            effective
                .check_path(&project.join("src/a.rs"), false)
                .is_ok()
        );
        // Lecture seule ; `..` ne sort pas de la portée ; chemin relatif refusé.
        assert!(
            effective
                .check_path(&project.join("src/a.rs"), true)
                .is_err()
        );
        assert!(
            effective
                .check_path(&project.join("../secret/cle"), false)
                .unwrap_err()
                .contains("hors de la portée")
        );
        assert!(effective.check_path(Path::new("src/a.rs"), false).is_err());
        #[cfg(unix)]
        {
            // Un lien dans la portée vers l'extérieur ne donne pas accès.
            let link = project.join("lien");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert!(effective.check_path(&link.join("cle"), false).is_err());
        }
    }

    #[test]
    fn accords_enregistres_et_revoques() {
        let path = std::env::temp_dir().join("cupride-grants/grants.toml");
        let _ = std::fs::remove_file(&path);
        let mut grants = Grants::load(&path).unwrap();
        grants.grant("bonjour", [Permission::Clipboard, Permission::Commands]);
        grants.save(&path).unwrap();
        let mut grants = Grants::load(&path).unwrap();
        assert_eq!(grants.of("bonjour").len(), 2);
        assert!(grants.revoke("bonjour", &Permission::Clipboard));
        assert!(!grants.revoke("bonjour", &Permission::Clipboard));
        assert_eq!(grants.of("bonjour"), [Permission::Commands].into());
        grants.forget("bonjour");
        assert!(grants.of("bonjour").is_empty());
    }
}
