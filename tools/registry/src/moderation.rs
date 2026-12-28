//! Modération du registre : vérification d'un index proposé par pull request (par rapport à
//! l'index fusionné), et retrait d'une version compromise.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use cupride_pkg::{Entry, Index, LocalIndex, PACKAGES_DIR, Release, verify, verify_signature};
use semver::Version;

/// Résultat de la vérification d'un index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Review {
    /// Paquets de l'index.
    pub packages: usize,
    /// Versions publiées.
    pub releases: usize,
    /// Versions ajoutées par rapport à l'index de base : `nom version`.
    pub added: Vec<String>,
    /// Versions retirées par rapport à l'index de base.
    pub yanked: Vec<String>,
    /// Problèmes : la pull request est à refuser s'il y en a.
    pub problems: Vec<String>,
}

/// Lit et vérifie l'index du dossier `dir` (empreintes de `snapshot.toml`, entrées valides).
fn load(dir: &Path) -> anyhow::Result<Index> {
    let cache = std::env::temp_dir().join(format!(
        "cupride-registry-verification-{}-{}",
        std::process::id(),
        dir.to_string_lossy()
            .bytes()
            .fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(u64::from(b)))
    ));
    let _ = std::fs::remove_dir_all(&cache);
    let result = Index::update(&cache, &LocalIndex(dir.to_path_buf()))
        .map(|(index, _)| index)
        .with_context(|| format!("index {}", dir.display()));
    let _ = std::fs::remove_dir_all(&cache);
    result
}

/// Version sans ses champs modifiables par les mainteneurs (retrait, téléchargements).
fn immutable(release: &Release) -> Release {
    Release {
        yanked: false,
        yank_reason: None,
        downloads: 0,
        ..release.clone()
    }
}

/// Vérifie l'index `dir` : empreintes, signatures par des clés connues, versions uniques ;
/// par rapport à l'index fusionné `base`, aucune version publiée modifiée ni supprimée (seul
/// le retrait est permis). `archives` : télécharge aussi les archives ajoutées et vérifie leur
/// empreinte et leur signature.
pub fn check(dir: &Path, base: Option<&Path>, archives: bool) -> anyhow::Result<Review> {
    let index = load(dir)?;
    let base = base.map(load).transpose()?;
    let mut review = Review::default();
    for (name, entry) in index.packages() {
        review.packages += 1;
        let mut seen = BTreeMap::new();
        for release in &entry.releases {
            review.releases += 1;
            let label = format!("{name} {}", release.version);
            if seen.insert(release.version.clone(), ()).is_some() {
                review
                    .problems
                    .push(format!("{label} : version publiée deux fois"));
            }
            if !cupride_pkg::valid_license(&release.license) {
                review.problems.push(format!(
                    "{label} : licence absente ou pas une expression SPDX (« {} »)",
                    release.license
                ));
            }
            if let Err(error) = verify_signature(
                name,
                release,
                index.keys.get(&release.key).map(String::as_str),
            ) {
                review.problems.push(format!("{label} : {error}"));
            }
            let before = base
                .as_ref()
                .and_then(|b| b.package(name))
                .and_then(|e| e.get(&release.version));
            match before {
                None if base.is_some() => {
                    review.added.push(label.clone());
                    if archives && !release.yanked {
                        let url = archive_location(&index, dir, release);
                        match cupride_pkg::download(&url) {
                            Ok(bytes) => {
                                if let Err(error) = verify(
                                    name,
                                    release,
                                    &bytes,
                                    index.keys.get(&release.key).map(String::as_str),
                                ) {
                                    review.problems.push(format!("{label} : {error}"));
                                }
                            }
                            Err(error) => review
                                .problems
                                .push(format!("{label} : archive {url} : {error}")),
                        }
                    }
                }
                None => {}
                Some(before) => {
                    if immutable(before) != immutable(release) {
                        review.problems.push(format!(
                            "{label} : version déjà publiée modifiée (seul le retrait est permis)"
                        ));
                    }
                    if release.yanked && !before.yanked {
                        review.yanked.push(label.clone());
                    }
                }
            }
        }
    }
    if let Some(base) = &base {
        for (name, entry) in base.packages() {
            for release in &entry.releases {
                let kept = index
                    .package(name)
                    .and_then(|e| e.get(&release.version))
                    .is_some();
                if !kept {
                    review.problems.push(format!(
                        "{name} {} : version publiée supprimée (la retirer plutôt : yank)",
                        release.version
                    ));
                }
            }
        }
    }
    Ok(review)
}

/// Adresse d'une archive ; relative, elle l'est au dossier de l'index.
fn archive_location(index: &Index, dir: &Path, release: &Release) -> String {
    let url = index.archive_url(release);
    if url.contains("://") || Path::new(&url).is_absolute() {
        url
    } else {
        dir.join(url).to_string_lossy().into_owned()
    }
}

/// Retire la version `version` du paquet `name` de l'index `dir`, pour la raison `reason`, et
/// recalcule les empreintes. Les utilisateurs qui l'ont installée en sont avertis à la
/// prochaine lecture de l'index ; elle n'est plus jamais installée.
pub fn yank(dir: &Path, name: &str, version: &Version, reason: &str) -> anyhow::Result<PathBuf> {
    ensure!(!reason.trim().is_empty(), "raison du retrait attendue");
    let file = dir.join(PACKAGES_DIR).join(format!("{name}.toml"));
    let text = std::fs::read_to_string(&file)
        .with_context(|| format!("paquet {name} absent de l'index ({})", file.display()))?;
    let mut entry: Entry = toml::from_str(&text).with_context(|| format!("{}", file.display()))?;
    let release = entry
        .releases
        .iter_mut()
        .find(|r| r.version == *version)
        .with_context(|| format!("{name} {version} n'est pas publié"))?;
    release.yanked = true;
    release.yank_reason = Some(reason.trim().to_owned());
    std::fs::write(&file, toml::to_string(&entry)?)?;
    crate::snapshot(dir)?;
    Ok(file)
}
