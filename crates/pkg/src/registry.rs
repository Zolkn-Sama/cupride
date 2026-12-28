//! Registre de paquets : un index dans un dépôt Git, lu en fichiers bruts (HTTPS, ou dossier
//! local), et gardé en cache pour fonctionner hors ligne.
//!
//! ```text
//! index/
//! ├── config.toml         nom du registre, adresse des archives
//! ├── keys.toml           clés publiques des auteurs (ed25519)
//! ├── snapshot.toml       empreinte SHA-256 de chaque entrée
//! └── packages/
//!     └── java.toml       une entrée par paquet : toutes ses versions
//! ```
//!
//! La mise à jour lit `snapshot.toml`, puis ne télécharge que les entrées dont l'empreinte a
//! changé, et vérifie chacune contre son empreinte.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::manifest::{Kind, PackageManifest, valid_name};

/// Fichiers de l'index.
pub const CONFIG_FILE: &str = "config.toml";
/// Clés publiques des auteurs.
pub const KEYS_FILE: &str = "keys.toml";
/// Empreintes des entrées.
pub const SNAPSHOT_FILE: &str = "snapshot.toml";
/// Dossier des entrées.
pub const PACKAGES_DIR: &str = "packages";

/// Accès aux fichiers de l'index (HTTPS, dossier local, tests).
pub trait Fetch {
    /// Contenu du fichier `path` (relatif à l'index, `/` comme séparateur), ou l'explication
    /// de l'échec (réseau, fichier absent).
    fn fetch(&self, path: &str) -> Result<Vec<u8>, String>;
}

/// Index dans un dossier local (`/chemin/index` ou `file:///chemin/index`).
#[derive(Debug, Clone)]
pub struct LocalIndex(pub PathBuf);

impl Fetch for LocalIndex {
    fn fetch(&self, path: &str) -> Result<Vec<u8>, String> {
        let file = path.split('/').fold(self.0.clone(), |p, part| p.join(part));
        std::fs::read(&file).map_err(|e| format!("{} : {e}", file.display()))
    }
}

/// Configuration du registre.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryConfig {
    /// Nom du registre.
    pub name: String,
    /// Adresse de base des archives, pour les entrées qui donnent une adresse relative.
    #[serde(default)]
    pub archives: Option<String>,
}

/// Une version publiée d'un paquet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Version.
    pub version: Version,
    /// Type.
    pub kind: Kind,
    /// Description.
    pub description: String,
    /// Catégorie.
    #[serde(default)]
    pub category: String,
    /// Mots-clés.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Licence.
    #[serde(default)]
    pub license: String,
    /// Auteurs.
    #[serde(default)]
    pub authors: Vec<String>,
    /// Version de l'API des plugins.
    #[serde(default)]
    pub api: Option<Version>,
    /// Dépendances : nom → versions acceptées.
    #[serde(default)]
    pub dependencies: BTreeMap<String, VersionReq>,
    /// Permissions déclarées (plugins), pour les montrer avant l'installation.
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Archive : adresse absolue, ou relative à `archives` du registre.
    pub archive: String,
    /// Empreinte SHA-256 de l'archive, en hexadécimal.
    pub sha256: String,
    /// Signature ed25519 de l'empreinte par l'auteur, en hexadécimal.
    pub signature: String,
    /// Clé de l'auteur qui a signé (identifiant dans `keys.toml`).
    pub key: String,
    /// Date de publication (AAAA-MM-JJ).
    #[serde(default)]
    pub published: String,
    /// Version retirée (compromise ou cassée) : jamais installée.
    #[serde(default)]
    pub yanked: bool,
    /// Raison du retrait.
    #[serde(default)]
    pub yank_reason: Option<String>,
    /// Téléchargements, pour la popularité.
    #[serde(default)]
    pub downloads: u64,
    /// Paquet de langage : nom du langage, pour les suggestions.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    /// Paquet de langage : extensions de ses fichiers, pour les suggestions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    /// Paquet de langage : noms de ses fichiers (`Makefile`…), pour les suggestions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filenames: Vec<String>,
}

impl Release {
    /// Entrée d'index d'une version, à partir de son manifeste et de son archive signée.
    pub fn from_manifest(
        manifest: &PackageManifest,
        archive: &str,
        sha256: &str,
        signature: &str,
        key: &str,
        published: &str,
        permissions: Vec<String>,
    ) -> Self {
        Self {
            version: manifest.version.clone(),
            kind: manifest.kind,
            description: manifest.description.clone(),
            category: manifest.category.clone(),
            keywords: manifest.keywords.clone(),
            license: manifest.license.clone(),
            authors: manifest.authors.clone(),
            api: manifest.api.clone(),
            dependencies: manifest.dependencies.clone(),
            permissions,
            archive: archive.to_owned(),
            sha256: sha256.to_owned(),
            signature: signature.to_owned(),
            key: key.to_owned(),
            published: published.to_owned(),
            yanked: false,
            yank_reason: None,
            downloads: 0,
            language: manifest
                .language
                .as_ref()
                .map(|l| l.name.clone())
                .unwrap_or_default(),
            extensions: manifest
                .language
                .as_ref()
                .map(|l| l.extensions.clone())
                .unwrap_or_default(),
            filenames: manifest
                .language
                .as_ref()
                .map(|l| l.filenames.clone())
                .unwrap_or_default(),
        }
    }
}

/// Entrée d'un paquet : toutes ses versions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Versions, dans l'ordre de publication.
    #[serde(default, rename = "release")]
    pub releases: Vec<Release>,
}

impl Entry {
    /// Dernière version non retirée.
    pub fn latest(&self) -> Option<&Release> {
        self.releases
            .iter()
            .filter(|r| !r.yanked)
            .max_by(|a, b| a.version.cmp(&b.version))
    }

    /// Version `version`.
    pub fn get(&self, version: &Version) -> Option<&Release> {
        self.releases.iter().find(|r| &r.version == version)
    }
}

/// Résultat d'une mise à jour de l'index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateReport {
    /// Entrées téléchargées (nouvelles ou changées).
    pub fetched: Vec<String>,
    /// Entrées retirées de l'index.
    pub removed: Vec<String>,
    /// Le registre était inaccessible : l'index en cache est utilisé.
    pub offline: Option<String>,
}

/// Problème avec l'index.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    /// Aucun index en cache, et le registre est inaccessible.
    #[error("registre inaccessible et aucun index en cache : {0}")]
    Unavailable(String),
    /// Fichier de l'index invalide.
    #[error("index invalide : {0}")]
    Invalid(String),
    /// Entrée dont le contenu ne correspond pas à son empreinte.
    #[error("entrée « {0} » altérée : son empreinte ne correspond pas à snapshot.toml")]
    Tampered(String),
    /// Cache illisible ou impossible à écrire.
    #[error("cache de l'index : {0}")]
    Cache(String),
}

/// Empreinte SHA-256, en hexadécimal.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Index du registre, en cache sur le disque.
#[derive(Debug, Clone, Default)]
pub struct Index {
    /// Configuration.
    pub config: RegistryConfig,
    /// Clés publiques des auteurs : identifiant → clé ed25519 en hexadécimal.
    pub keys: BTreeMap<String, String>,
    /// Empreinte de chaque entrée.
    snapshot: BTreeMap<String, String>,
    /// Entrées.
    entries: BTreeMap<String, Entry>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Snapshot {
    #[serde(default)]
    packages: BTreeMap<String, String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Keys {
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

fn parse<T: for<'de> Deserialize<'de>>(bytes: &[u8], what: &str) -> Result<T, RegistryError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| RegistryError::Invalid(format!("{what} : pas de l'UTF-8")))?;
    toml::from_str(text).map_err(|e| RegistryError::Invalid(format!("{what} : {}", e.message())))
}

impl Index {
    /// Index en cache dans `cache` ; vide s'il n'y en a pas.
    pub fn load(cache: &Path) -> Result<Self, RegistryError> {
        let read = |name: &str| std::fs::read(cache.join(name)).ok();
        let mut index = Self::default();
        if let Some(bytes) = read(CONFIG_FILE) {
            index.config = parse(&bytes, CONFIG_FILE)?;
        }
        if let Some(bytes) = read(KEYS_FILE) {
            index.keys = parse::<Keys>(&bytes, KEYS_FILE)?.keys;
        }
        if let Some(bytes) = read(SNAPSHOT_FILE) {
            index.snapshot = parse::<Snapshot>(&bytes, SNAPSHOT_FILE)?.packages;
        }
        for name in index.snapshot.keys() {
            let path = format!("{PACKAGES_DIR}/{name}.toml");
            if let Some(bytes) = read(&path) {
                index.entries.insert(name.clone(), parse(&bytes, &path)?);
            }
        }
        Ok(index)
    }

    /// Met à jour le cache `cache` depuis le registre `source` : seules les entrées changées
    /// sont téléchargées. Registre inaccessible : l'index en cache est gardé.
    pub fn update(cache: &Path, source: &dyn Fetch) -> Result<(Self, UpdateReport), RegistryError> {
        let mut index = Self::load(cache)?;
        let snapshot = match source.fetch(SNAPSHOT_FILE) {
            Ok(bytes) => bytes,
            Err(reason) => {
                if index.snapshot.is_empty() && !cache.join(SNAPSHOT_FILE).exists() {
                    return Err(RegistryError::Unavailable(reason));
                }
                tracing::warn!("registre inaccessible, index en cache : {reason}");
                let report = UpdateReport {
                    offline: Some(reason),
                    ..UpdateReport::default()
                };
                return Ok((index, report));
            }
        };
        let fetched_snapshot: Snapshot = parse(&snapshot, SNAPSHOT_FILE)?;
        let write = |name: &str, bytes: &[u8]| -> Result<(), RegistryError> {
            let path = name
                .split('/')
                .fold(cache.to_path_buf(), |p, part| p.join(part));
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| RegistryError::Cache(e.to_string()))?;
            }
            // Écriture atomique : fichier temporaire, puis renommage.
            let temporary = path.with_extension("tmp");
            std::fs::write(&temporary, bytes)
                .and_then(|()| std::fs::rename(&temporary, &path))
                .map_err(|e| RegistryError::Cache(format!("{} : {e}", path.display())))
        };
        let mut report = UpdateReport::default();
        for file in [CONFIG_FILE, KEYS_FILE] {
            if let Ok(bytes) = source.fetch(file) {
                match file {
                    CONFIG_FILE => index.config = parse(&bytes, file)?,
                    _ => index.keys = parse::<Keys>(&bytes, file)?.keys,
                }
                write(file, &bytes)?;
            }
        }
        for (name, hash) in &fetched_snapshot.packages {
            if !valid_name(name) {
                return Err(RegistryError::Invalid(format!("nom de paquet « {name} »")));
            }
            let cached = index.snapshot.get(name) == Some(hash) && index.entries.contains_key(name);
            if cached {
                continue;
            }
            let path = format!("{PACKAGES_DIR}/{name}.toml");
            let bytes = source
                .fetch(&path)
                .map_err(|e| RegistryError::Invalid(format!("{path} : {e}")))?;
            if &sha256_hex(&bytes) != hash {
                return Err(RegistryError::Tampered(name.clone()));
            }
            let entry: Entry = parse(&bytes, &path)?;
            write(&path, &bytes)?;
            index.entries.insert(name.clone(), entry);
            report.fetched.push(name.clone());
        }
        for name in index.snapshot.keys() {
            if !fetched_snapshot.packages.contains_key(name) {
                report.removed.push(name.clone());
                let _ = std::fs::remove_file(cache.join(PACKAGES_DIR).join(format!("{name}.toml")));
            }
        }
        for name in &report.removed {
            index.entries.remove(name);
        }
        index.snapshot = fetched_snapshot.packages;
        write(SNAPSHOT_FILE, &snapshot)?;
        Ok((index, report))
    }

    /// Entrée du paquet `name`.
    pub fn package(&self, name: &str) -> Option<&Entry> {
        self.entries.get(name)
    }

    /// Paquets de l'index : nom et entrée.
    pub fn packages(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.entries.iter().map(|(n, e)| (n.as_str(), e))
    }

    /// Paquets dont le nom, la description, la catégorie ou un mot-clé contient `query` (sans
    /// tenir compte de la casse) : nom et dernière version, par nom.
    pub fn search(&self, query: &str) -> Vec<(&str, &Release)> {
        let query = query.to_lowercase();
        self.entries
            .iter()
            .filter_map(|(name, entry)| Some((name.as_str(), entry.latest()?)))
            .filter(|(name, release)| {
                query.is_empty()
                    || name.contains(&query)
                    || release.description.to_lowercase().contains(&query)
                    || release.category.to_lowercase().contains(&query)
                    || release
                        .keywords
                        .iter()
                        .any(|k| k.to_lowercase().contains(&query))
            })
            .collect()
    }

    /// Adresse de l'archive d'une version : absolue, ou relative à `archives` du registre.
    pub fn archive_url(&self, release: &Release) -> String {
        if release.archive.contains("://") || Path::new(&release.archive).is_absolute() {
            return release.archive.clone();
        }
        match &self.config.archives {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), release.archive),
            None => release.archive.clone(),
        }
    }
}

/// Écrit un index dans le dossier `dir` (outil de publication, tests) : configuration, clés,
/// entrées et empreintes.
pub fn write_index(
    dir: &Path,
    config: &RegistryConfig,
    keys: &BTreeMap<String, String>,
    entries: &BTreeMap<String, Entry>,
) -> Result<(), String> {
    let packages = dir.join(PACKAGES_DIR);
    std::fs::create_dir_all(&packages).map_err(|e| e.to_string())?;
    let to_string = |value: &dyn erased::Ser| value.to_toml();
    std::fs::write(dir.join(CONFIG_FILE), to_string(config)?).map_err(|e| e.to_string())?;
    std::fs::write(
        dir.join(KEYS_FILE),
        to_string(&Keys { keys: keys.clone() })?,
    )
    .map_err(|e| e.to_string())?;
    let mut snapshot = Snapshot::default();
    for (name, entry) in entries {
        let text = to_string(entry)?;
        snapshot
            .packages
            .insert(name.clone(), sha256_hex(text.as_bytes()));
        std::fs::write(packages.join(format!("{name}.toml")), text).map_err(|e| e.to_string())?;
    }
    std::fs::write(dir.join(SNAPSHOT_FILE), to_string(&snapshot)?).map_err(|e| e.to_string())
}

/// Sérialisation en TOML de types différents derrière une même fonction.
mod erased {
    pub(super) trait Ser {
        fn to_toml(&self) -> Result<String, String>;
    }

    impl<T: serde::Serialize> Ser for T {
        fn to_toml(&self) -> Result<String, String> {
            toml::to_string(self).map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use super::*;

    pub(crate) fn release(version: &str, description: &str) -> Release {
        Release {
            version: Version::parse(version).unwrap(),
            kind: Kind::Language,
            description: description.to_owned(),
            category: "langages".to_owned(),
            keywords: vec!["jvm".to_owned()],
            license: "MIT".to_owned(),
            authors: vec![],
            api: None,
            dependencies: BTreeMap::new(),
            permissions: vec![],
            archive: format!("java-{version}.tar.gz"),
            sha256: "00".to_owned(),
            signature: "00".to_owned(),
            key: "ada".to_owned(),
            published: "2026-12-28".to_owned(),
            yanked: false,
            yank_reason: None,
            downloads: 0,
            language: String::new(),
            extensions: vec![],
            filenames: vec![],
        }
    }

    /// Source qui compte les fichiers téléchargés.
    struct Counting<'a> {
        inner: LocalIndex,
        fetched: &'a RefCell<Vec<String>>,
        online: bool,
    }

    impl Fetch for Counting<'_> {
        fn fetch(&self, path: &str) -> Result<Vec<u8>, String> {
            if !self.online {
                return Err("réseau injoignable".to_owned());
            }
            self.fetched.borrow_mut().push(path.to_owned());
            self.inner.fetch(path)
        }
    }

    fn dirs(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("cupride-registre-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        (root.join("index"), root.join("cache"))
    }

    fn entries(pairs: &[(&str, Entry)]) -> BTreeMap<String, Entry> {
        pairs
            .iter()
            .map(|(n, e)| ((*n).to_owned(), e.clone()))
            .collect()
    }

    #[test]
    fn mise_a_jour_incrementale_et_hors_ligne() {
        let (index_dir, cache) = dirs("incremental");
        let config = RegistryConfig {
            name: "test".to_owned(),
            archives: Some("https://exemple.org/archives".to_owned()),
        };
        let keys = BTreeMap::from([("ada".to_owned(), "cle".to_owned())]);
        let java = Entry {
            releases: vec![release("0.1.0", "Java"), release("0.2.0", "Java, jdtls")],
        };
        let go = Entry {
            releases: vec![release("1.0.0", "Go")],
        };
        write_index(
            &index_dir,
            &config,
            &keys,
            &entries(&[("java", java.clone()), ("go", go.clone())]),
        )
        .unwrap();
        let fetched = RefCell::new(Vec::new());
        let source = |online| Counting {
            inner: LocalIndex(index_dir.clone()),
            fetched: &fetched,
            online,
        };

        // Première mise à jour : tout.
        let (index, report) = Index::update(&cache, &source(true)).unwrap();
        assert_eq!(report.fetched, ["go", "java"]);
        assert_eq!(
            index.package("java").unwrap().latest().unwrap().version,
            Version::new(0, 2, 0)
        );
        assert_eq!(index.keys["ada"], "cle");
        let latest = index.package("java").unwrap().latest().unwrap().clone();
        assert_eq!(
            index.archive_url(&latest),
            "https://exemple.org/archives/java-0.2.0.tar.gz"
        );

        // Rien n'a changé : seul snapshot.toml (et la configuration) est relu.
        fetched.borrow_mut().clear();
        let (_, report) = Index::update(&cache, &source(true)).unwrap();
        assert!(report.fetched.is_empty());
        assert!(!fetched.borrow().iter().any(|f| f.starts_with("packages/")));

        // Une nouvelle version de go, java retiré de l'index : seul go est relu.
        let go = Entry {
            releases: vec![release("1.0.0", "Go"), release("1.1.0", "Go, gopls")],
        };
        let _ = std::fs::remove_dir_all(&index_dir);
        write_index(&index_dir, &config, &keys, &entries(&[("go", go)])).unwrap();
        fetched.borrow_mut().clear();
        let (index, report) = Index::update(&cache, &source(true)).unwrap();
        assert_eq!(report.fetched, ["go"]);
        assert_eq!(report.removed, ["java"]);
        assert!(index.package("java").is_none());
        assert_eq!(
            fetched
                .borrow()
                .iter()
                .filter(|f| f.starts_with("packages/"))
                .count(),
            1
        );

        // Hors ligne : l'index en cache, avec l'explication.
        let (index, report) = Index::update(&cache, &source(false)).unwrap();
        assert_eq!(report.offline.as_deref(), Some("réseau injoignable"));
        assert_eq!(
            index.package("go").unwrap().latest().unwrap().version,
            Version::new(1, 1, 0)
        );
        // Relu depuis le cache seul.
        let cached = Index::load(&cache).unwrap();
        assert_eq!(cached.search("gopls").len(), 1);
    }

    #[test]
    fn sans_cache_ni_registre() {
        let (index_dir, cache) = dirs("absent");
        let error = Index::update(&cache, &LocalIndex(index_dir)).unwrap_err();
        assert!(matches!(error, RegistryError::Unavailable(_)), "{error}");
    }

    #[test]
    fn entree_alteree_refusee() {
        let (index_dir, cache) = dirs("altere");
        write_index(
            &index_dir,
            &RegistryConfig::default(),
            &BTreeMap::new(),
            &entries(&[(
                "java",
                Entry {
                    releases: vec![release("1.0.0", "Java")],
                },
            )]),
        )
        .unwrap();
        // L'entrée est modifiée après le calcul des empreintes.
        let path = index_dir.join("packages/java.toml");
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("Java", "Javascript");
        std::fs::write(&path, text).unwrap();
        let error = Index::update(&cache, &LocalIndex(index_dir)).unwrap_err();
        assert_eq!(error, RegistryError::Tampered("java".to_owned()));
        assert!(Index::load(&cache).unwrap().package("java").is_none());
    }

    #[test]
    fn recherche_et_versions_retirees() {
        let mut yanked = release("2.0.0", "Java");
        yanked.yanked = true;
        let entry = Entry {
            releases: vec![release("1.0.0", "Java"), yanked],
        };
        assert_eq!(entry.latest().unwrap().version, Version::new(1, 0, 0));
        let mut index = Index::default();
        index.entries.insert("java".to_owned(), entry);
        assert_eq!(index.search("JVM").len(), 1);
        assert_eq!(index.search("langages").len(), 1);
        assert!(index.search("python").is_empty());
        assert_eq!(index.search("").len(), 1);
    }
}
