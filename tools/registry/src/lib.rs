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

mod moderation;

pub use moderation::{Review, check, yank};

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

/// Plugin compilé depuis l'espace de travail, en WebAssembly.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CargoBuild {
    /// Paquet Cargo du plugin.
    pub cargo: String,
    /// Chemin du composant dans le paquet.
    pub to: String,
}

/// Contenu de `source.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sources {
    /// Fichiers repris en amont.
    #[serde(default)]
    pub fetch: Vec<Fetch>,
    /// Plugin à compiler.
    #[serde(default)]
    pub build: Option<CargoBuild>,
}

/// Compile le plugin `build` (cible `wasm32-unknown-unknown`, dossier de compilation
/// `target`) et en fait le composant.
fn compile_plugin(build: &CargoBuild, target: &Path) -> anyhow::Result<Vec<u8>> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let output = std::process::Command::new(cargo)
        .args([
            "build",
            "--quiet",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "-p",
            &build.cargo,
            "--target-dir",
        ])
        .arg(target)
        .output()
        .context("cargo lancé")?;
    ensure!(
        output.status.success(),
        "compilation de {} : {}",
        build.cargo,
        String::from_utf8_lossy(&output.stderr)
    );
    let module = target
        .join("wasm32-unknown-unknown/release")
        .join(format!("{}.wasm", build.cargo.replace('-', "_")));
    let module = std::fs::read(&module).with_context(|| format!("{}", module.display()))?;
    cupride_plugin_pack::pack(&module)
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
    if let Some(build) = &sources.build {
        ensure!(safe(&build.to), "{} : chemin hors du paquet", build.to);
        let target = work
            .parent()
            .map_or_else(|| work.join(".cible"), |p| p.join(".cible"));
        let component = compile_plugin(build, &target)?;
        std::fs::write(work.join(&build.to), component)?;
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
    if let Some(plugin) = manifest.plugin_toml() {
        // Le plugin se charge et s'active dans un vrai hôte.
        let parsed = cupride_plugin_host::Manifest::parse(&plugin, work)
            .map_err(|e| anyhow::anyhow!("{} : [plugin] : {e}", manifest.name))?;
        let component = std::fs::read(&parsed.component)
            .with_context(|| format!("composant absent : {}", parsed.component.display()))?;
        let mut host = cupride_plugin_host::PluginHost::new(cupride_plugin_host::Limits::default());
        host.load_bytes(parsed, &component)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if let Some(cupride_plugin_host::PluginState::Disabled(reason)) = host.state(&manifest.name)
        {
            bail!("{} : le plugin ne s'active pas : {reason}", manifest.name);
        }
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

/// Publication préparée : l'archive à déposer et l'entrée d'index à proposer.
#[derive(Debug, Clone)]
pub struct Publication {
    /// Manifeste du paquet publié.
    pub manifest: PackageManifest,
    /// Archive signée, à publier à l'adresse de l'entrée.
    pub archive: PathBuf,
    /// Entrée d'index (`packages/<nom>.toml`), versions précédentes comprises.
    pub entry: PathBuf,
    /// Empreinte de l'archive.
    pub sha256: String,
    /// Avertissements de la vérification.
    pub warnings: Vec<String>,
}

/// Prépare la publication du paquet `source` dans `out` : vérification, empaquetage,
/// signature, et entrée d'index complétée de la nouvelle version (`existing` : l'entrée
/// actuelle du registre). `archive_url` : adresse où l'archive sera déposée (sinon son nom).
pub fn publish(
    source: &Path,
    out: &Path,
    key: &AuthorKey,
    key_id: &str,
    archive_url: Option<&str>,
    existing: Option<Entry>,
    date: &str,
) -> anyhow::Result<Publication> {
    let work = out.join(".construction");
    let manifest = assemble(source, &work)?;
    let warnings = validate(&manifest, &work)?;
    let mut entry = existing.unwrap_or_default();
    ensure!(
        entry.get(&manifest.version).is_none(),
        "{} {} est déjà publié : changer la version dans {MANIFEST_FILE}",
        manifest.name,
        manifest.version
    );
    let archive = pack(&work).map_err(anyhow::Error::msg)?;
    let _ = std::fs::remove_dir_all(&work);
    let file = format!("{}-{}.tar.gz", manifest.name, manifest.version);
    let sha = sha256_hex(&archive);
    let url = archive_url.map_or_else(
        || file.clone(),
        |base| format!("{}/{file}", base.trim_end_matches('/')),
    );
    entry.releases.push(Release::from_manifest(
        &manifest,
        &url,
        &sha,
        &key.sign(&sha),
        key_id,
        date,
        manifest.permissions(),
    ));
    std::fs::create_dir_all(out.join("packages"))?;
    let archive_path = out.join(&file);
    std::fs::write(&archive_path, &archive)?;
    let entry_path = out.join("packages").join(format!("{}.toml", manifest.name));
    std::fs::write(&entry_path, toml::to_string(&entry)?)?;
    Ok(Publication {
        manifest,
        archive: archive_path,
        entry: entry_path,
        sha256: sha,
        warnings,
    })
}

/// Recalcule `snapshot.toml` d'un index (après la fusion d'une entrée) ; renvoie le nombre de
/// paquets. Chaque entrée doit être valide.
pub fn snapshot(index: &Path) -> anyhow::Result<usize> {
    let mut packages = BTreeMap::new();
    let dir = index.join(cupride_pkg::PACKAGES_DIR);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .with_context(|| format!("{}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    files.sort();
    for file in files {
        let name = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        ensure!(
            cupride_pkg::valid_name(&name),
            "{} : nom de paquet invalide",
            file.display()
        );
        let bytes = std::fs::read(&file)?;
        let text = std::str::from_utf8(&bytes).with_context(|| format!("{}", file.display()))?;
        let _: Entry = toml::from_str(text).with_context(|| format!("{}", file.display()))?;
        packages.insert(name, sha256_hex(&bytes));
    }
    let count = packages.len();
    #[derive(serde::Serialize)]
    struct Snapshot {
        packages: BTreeMap<String, String>,
    }
    std::fs::write(
        index.join(cupride_pkg::SNAPSHOT_FILE),
        toml::to_string(&Snapshot { packages })?,
    )?;
    Ok(count)
}

/// Date du jour (AAAA-MM-JJ, UTC).
pub fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Jours depuis 1970 → date civile (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Clé d'auteur du fichier `path`, créée (et gardée) si elle n'existe pas encore. Renvoie la
/// clé et vrai si elle vient d'être créée.
pub fn author_key(path: &Path) -> anyhow::Result<(AuthorKey, bool)> {
    if let Ok(text) = std::fs::read_to_string(path) {
        let key = AuthorKey::from_secret_hex(&text)
            .with_context(|| format!("{} : clé secrète invalide", path.display()))?;
        return Ok((key, false));
    }
    let (key, secret) = new_key()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, secret)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok((key, true))
}
