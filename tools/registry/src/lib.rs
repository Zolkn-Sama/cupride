//! Construction du registre : des sources de paquets aux archives signées et à l'index.
//!
//! Un dossier source contient le `package.toml` du paquet, ses fichiers propres (requêtes
//! écrites pour CuprIDE, notices), et un `source.toml` qui épingle les fichiers repris en amont
//! (grammaires WebAssembly, requêtes) par leur adresse et leur empreinte :
//!
//! ```toml
//! [[fetch]]
//! url = "https://github.com/tree-sitter/tree-sitter-java/releases/download/v0.23.5/tree-sitter-java.wasm"
//! sha256 = "4fdeac4c…"
//! to = "tree-sitter-java.wasm"
//!
//! [[fetch]]
//! url = "https://raw.githubusercontent.com/tree-sitter/tree-sitter-cpp/v0.23.4/queries/highlights.scm"
//! sha256 = "52136576…"
//! to = "queries/highlights.scm"
//! append = true             # à la suite du fichier précédent (C++ après C)
//! ```

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail, ensure};
use cupride_pkg::{
    AuthorKey, Entry, Kind, MANIFEST_FILE, PackageManifest, RegistryConfig, Release, download,
    pack, sha256_hex, write_index,
};
use serde::Deserialize;

/// Fichier des sources en amont, dans un dossier source.
pub const SOURCE_FILE: &str = "source.toml";

/// Fichier repris en amont.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fetch {
    /// Adresse (`https://`, `file://` ou chemin).
    pub url: String,
    /// Empreinte SHA-256 attendue.
    pub sha256: String,
    /// Chemin dans le paquet.
    pub to: String,
    /// À la suite du fichier existant (requêtes qui en étendent d'autres).
    #[serde(default)]
    pub append: bool,
}

/// Contenu de `source.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sources {
    /// Fichiers repris en amont.
    #[serde(default)]
    pub fetch: Vec<Fetch>,
}

fn safe(path: &str) -> bool {
    let path = Path::new(path);
    !path.is_absolute() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn copy_dir(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == SOURCE_FILE {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Assemble le paquet du dossier source `source` dans `work` : ses fichiers, et ceux repris en
/// amont, vérifiés par leur empreinte.
pub fn assemble(source: &Path, work: &Path) -> anyhow::Result<PackageManifest> {
    let _ = std::fs::remove_dir_all(work);
    copy_dir(source, work).with_context(|| format!("copie de {}", source.display()))?;
    let sources: Sources = match std::fs::read_to_string(source.join(SOURCE_FILE)) {
        Ok(text) => toml::from_str(&text)
            .with_context(|| format!("{}", source.join(SOURCE_FILE).display()))?,
        Err(_) => Sources::default(),
    };
    for fetch in &sources.fetch {
        ensure!(safe(&fetch.to), "{} : chemin hors du paquet", fetch.to);
        let bytes = download(&fetch.url).map_err(anyhow::Error::msg)?;
        let actual = sha256_hex(&bytes);
        ensure!(
            actual == fetch.sha256.to_lowercase(),
            "{} : empreinte {actual}, attendue {} (fichier changé en amont ?)",
            fetch.url,
            fetch.sha256
        );
        let target = fetch
            .to
            .split('/')
            .fold(work.to_path_buf(), |p, part| p.join(part));
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut content = if fetch.append {
            std::fs::read(&target).unwrap_or_default()
        } else {
            Vec::new()
        };
        if !content.is_empty() && !content.ends_with(b"\n") {
            content.push(b'\n');
        }
        content.extend_from_slice(&bytes);
        std::fs::write(&target, content)?;
    }
    let text = std::fs::read_to_string(work.join(MANIFEST_FILE))
        .with_context(|| format!("{MANIFEST_FILE} absent de {}", source.display()))?;
    PackageManifest::parse(&text).map_err(|e| anyhow::anyhow!("{} : {e}", source.display()))
}

/// Vérifie qu'un paquet assemblé fonctionne : fichiers cités présents ; pour un langage, la
/// grammaire se charge et sa requête de coloration se prépare.
pub fn validate(manifest: &PackageManifest, work: &Path) -> anyhow::Result<Vec<String>> {
    let mut warnings = Vec::new();
    let exists = |relative: &str| work.join(relative).is_file();
    if let Some(section) = &manifest.theme {
        ensure!(
            exists(&section.file),
            "fichier du thème absent : {}",
            section.file
        );
    }
    if let Some(section) = &manifest.keymap {
        ensure!(
            exists(&section.file),
            "fichier des raccourcis absent : {}",
            section.file
        );
    }
    if let Some(language) = &manifest.language {
        let files = cupride_core::language::LanguageFiles {
            language: cupride_core::language::PackageLanguage {
                name: format!("{} (vérification {})", language.name, manifest.name),
                extensions: Vec::new(),
                ..Default::default()
            },
            grammar: language.grammar.as_ref().map(|g| work.join(g)),
            queries: Some(work.join(language.queries.as_deref().unwrap_or("queries"))),
        };
        cupride_core::language::install_language(&files).map_err(anyhow::Error::msg)?;
        if language.grammar.is_some() {
            let config = cupride_core::syntax::config_for(&files.language.name)
                .context("langage non installé")?;
            ensure!(
                config.has_highlights(),
                "{} : requête de coloration invalide pour la grammaire (voir le journal)",
                manifest.name
            );
            let (folds, symbols) = config.has_structure();
            if !folds {
                warnings.push(format!(
                    "{} : pas de requête de repliage valide",
                    manifest.name
                ));
            }
            if !symbols {
                warnings.push(format!(
                    "{} : pas de requête de symboles valide",
                    manifest.name
                ));
            }
        }
    }
    Ok(warnings)
}

/// Options de construction du registre.
#[derive(Debug)]
pub struct Build<'a> {
    /// Dossiers sources des paquets.
    pub sources: Vec<PathBuf>,
    /// Dossier de sortie : `index/` et `archives/`.
    pub out: PathBuf,
    /// Clé de l'auteur qui signe.
    pub key: &'a AuthorKey,
    /// Identifiant de la clé dans `keys.toml`.
    pub key_id: String,
    /// Nom du registre.
    pub name: String,
    /// Adresse publique des archives (base des adresses relatives).
    pub archives: Option<String>,
    /// Date de publication (AAAA-MM-JJ).
    pub date: String,
}

/// Construit (ou complète) le registre : chaque paquet est assemblé, vérifié, empaqueté et
/// signé ; les versions déjà publiées sont gardées. Renvoie les paquets publiés et les
/// avertissements.
pub fn build(options: &Build<'_>) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    let index_dir = options.out.join("index");
    let archives = options.out.join("archives");
    std::fs::create_dir_all(&archives)?;
    // Versions déjà publiées.
    let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    if index_dir.join("snapshot.toml").exists() {
        let cache = options.out.join(".cache-index");
        let (index, _) =
            cupride_pkg::Index::update(&cache, &cupride_pkg::LocalIndex(index_dir.clone()))
                .context("index existant")?;
        for (name, entry) in index.packages() {
            entries.insert(name.to_owned(), entry.clone());
        }
        keys = index.keys.clone();
        let _ = std::fs::remove_dir_all(cache);
    }
    let public = options.key.public_hex();
    if let Some(existing) = keys.get(&options.key_id)
        && *existing != public
    {
        bail!(
            "la clé « {} » du registre n'est pas celle fournie",
            options.key_id
        );
    }
    keys.insert(options.key_id.clone(), public);
    let mut published = Vec::new();
    let mut warnings = Vec::new();
    let work_root = options.out.join(".construction");
    for source in &options.sources {
        let work = work_root.join(source.file_name().unwrap_or_default());
        let manifest = assemble(source, &work)?;
        warnings.extend(validate(&manifest, &work)?);
        let entry = entries.entry(manifest.name.clone()).or_default();
        if entry.get(&manifest.version).is_some() {
            warnings.push(format!(
                "{} {} déjà publié : inchangé (changer la version pour publier)",
                manifest.name, manifest.version
            ));
            continue;
        }
        let archive = pack(&work).map_err(anyhow::Error::msg)?;
        let file = format!("{}-{}.tar.gz", manifest.name, manifest.version);
        std::fs::write(archives.join(&file), &archive)?;
        let sha = sha256_hex(&archive);
        let release = Release::from_manifest(
            &manifest,
            &file,
            &sha,
            &options.key.sign(&sha),
            &options.key_id,
            &options.date,
            manifest.permissions(),
        );
        entry.releases.push(release);
        published.push(format!(
            "{} {} [{}]",
            manifest.name,
            manifest.version,
            kind_name(manifest.kind)
        ));
    }
    let _ = std::fs::remove_dir_all(&work_root);
    let config = RegistryConfig {
        name: options.name.clone(),
        archives: Some(
            options
                .archives
                .clone()
                .unwrap_or_else(|| archives.to_string_lossy().into_owned()),
        ),
    };
    write_index(&index_dir, &config, &keys, &entries).map_err(anyhow::Error::msg)?;
    Ok((published, warnings))
}

fn kind_name(kind: Kind) -> &'static str {
    kind.as_str()
}

/// Nouvelle clé d'auteur, tirée de l'aléa du système.
pub fn new_key() -> anyhow::Result<(AuthorKey, String)> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("aléa du système : {e}"))?;
    let hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
    Ok((AuthorKey::from_secret(secret), hex))
}
