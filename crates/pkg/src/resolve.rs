//! Résolution des dépendances avec `pubgrub` : des versions compatibles pour les paquets
//! demandés et tout ce dont ils dépendent, ou l'explication du conflit.
//!
//! Les versions candidates sont celles de l'index (sauf celles retirées) ; une dépendance
//! accepte exactement les versions connues qui satisfont sa contrainte semver.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use pubgrub::{DerivationTree, External, OfflineDependencyProvider, PubGrubError, Ranges};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::registry::Index;

/// Paquet racine de la résolution : la demande de l'utilisateur.
const ROOT: &str = "(demande)";

type Provider = OfflineDependencyProvider<String, Ranges<Version>>;

/// Échec de la résolution.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// Paquet absent du registre.
    #[error("paquet inconnu : « {0} »")]
    Unknown(String),
    /// Aucun ensemble de versions compatible : l'explication, ligne par ligne.
    #[error("dépendances incompatibles :\n{0}")]
    Conflict(String),
}

/// Versions à installer, par paquet.
pub type Resolution = BTreeMap<String, Version>;

/// Contraintes connues, pour expliquer un conflit avec les termes du manifeste.
#[derive(Default)]
struct Requirements {
    /// (dépendant, version) → dépendance → contrainte.
    of: BTreeMap<(String, String), BTreeMap<String, VersionReq>>,
    /// Versions disponibles de chaque paquet.
    available: BTreeMap<String, Vec<Version>>,
}

/// Versions de l'index qui satisfont `requirement`.
fn matching(versions: &[Version], requirement: &VersionReq) -> Ranges<Version> {
    versions
        .iter()
        .filter(|v| requirement.matches(v))
        .fold(Ranges::empty(), |set, v| {
            set.union(&Ranges::singleton(v.clone()))
        })
}

/// Résout les paquets demandés (`requests` : nom, versions acceptées). Les paquets de `locked`
/// (installés, et pas mis à jour) gardent leur version.
pub fn resolve(
    index: &Index,
    requests: &[(String, VersionReq)],
    locked: &BTreeMap<String, Version>,
) -> Result<Resolution, ResolveError> {
    for (name, _) in requests {
        if index.package(name).is_none() {
            return Err(ResolveError::Unknown(name.clone()));
        }
    }
    let mut info = Requirements::default();
    for (name, entry) in index.packages() {
        let mut versions: Vec<Version> = entry
            .releases
            .iter()
            .filter(|r| !r.yanked || locked.get(name) == Some(&r.version))
            .map(|r| r.version.clone())
            .collect();
        versions.sort();
        info.available.insert(name.to_owned(), versions);
    }
    let mut provider = Provider::new();
    for (name, entry) in index.packages() {
        for release in entry.releases.iter().filter(|r| {
            info.available
                .get(name)
                .is_some_and(|v| v.contains(&r.version))
        }) {
            let dependencies: Vec<(String, Ranges<Version>)> = release
                .dependencies
                .iter()
                .map(|(dep, req)| {
                    let versions = info.available.get(dep).map_or(&[][..], Vec::as_slice);
                    (dep.clone(), matching(versions, req))
                })
                .collect();
            info.of.insert(
                (name.to_owned(), release.version.to_string()),
                release.dependencies.clone(),
            );
            provider.add_dependencies(name.to_owned(), release.version.clone(), dependencies);
        }
    }
    // La demande : les paquets voulus, et ceux déjà installés à leur version.
    let mut root: BTreeMap<String, VersionReq> = requests.iter().cloned().collect();
    for (name, version) in locked {
        if !root.contains_key(name) && info.available.contains_key(name) {
            let exact = VersionReq::parse(&format!("={version}")).expect("version exacte valide");
            root.insert(name.clone(), exact);
        }
    }
    let root_version = Version::new(0, 0, 0);
    let root_dependencies: Vec<(String, Ranges<Version>)> = root
        .iter()
        .map(|(name, req)| {
            let versions = info.available.get(name).map_or(&[][..], Vec::as_slice);
            (name.clone(), matching(versions, req))
        })
        .collect();
    info.of
        .insert((ROOT.to_owned(), root_version.to_string()), root.clone());
    provider.add_dependencies(ROOT.to_owned(), root_version.clone(), root_dependencies);
    match pubgrub::resolve(&provider, ROOT.to_owned(), root_version) {
        Ok(selected) => Ok(selected
            .into_iter()
            .filter(|(name, _)| name != ROOT)
            .collect()),
        Err(PubGrubError::NoSolution(mut tree)) => {
            tree.collapse_no_versions();
            Err(ResolveError::Conflict(explain(&tree, &info)))
        }
        Err(error) => Err(ResolveError::Conflict(error.to_string())),
    }
}

/// Nom d'un paquet dans l'explication.
fn shown(name: &str) -> String {
    if name == ROOT {
        "la demande".to_owned()
    } else {
        format!("« {name} »")
    }
}

/// Versions d'un ensemble, en clair.
fn versions_text(set: &Ranges<Version>) -> String {
    if *set == Ranges::full() {
        return "toute version".to_owned();
    }
    let text = set.to_string();
    if text == "∅" {
        "aucune version".to_owned()
    } else {
        text.replace(" | ", ", ")
    }
}

/// Explication du conflit : les faits qui le causent, une ligne chacun.
fn explain(tree: &DerivationTree<String, Ranges<Version>, String>, info: &Requirements) -> String {
    let mut facts = BTreeSet::new();
    collect(tree, info, &mut facts);
    let mut out = String::new();
    for fact in facts {
        let _ = writeln!(out, "- {fact}");
    }
    out.push_str("Aucun ensemble de versions ne satisfait tout cela à la fois.");
    out
}

fn collect(
    tree: &DerivationTree<String, Ranges<Version>, String>,
    info: &Requirements,
    facts: &mut BTreeSet<String>,
) {
    match tree {
        DerivationTree::Derived(derived) => {
            collect(&derived.cause1, info, facts);
            collect(&derived.cause2, info, facts);
        }
        DerivationTree::External(external) => match external {
            External::NotRoot(..) => {}
            External::NoVersions(package, set) => {
                let available = info.available.get(package).cloned().unwrap_or_default();
                let available = if available.is_empty() {
                    "aucune n'est publiée".to_owned()
                } else {
                    let list: Vec<String> = available.iter().map(ToString::to_string).collect();
                    format!("disponibles : {}", list.join(", "))
                };
                facts.insert(format!(
                    "aucune version de {} ne convient parmi {} ({available})",
                    shown(package),
                    versions_text(set)
                ));
            }
            External::FromDependencyOf(package, versions, dependency, dependency_versions) => {
                // Contrainte écrite dans le manifeste, si la version du dépendant est unique.
                let requirement = versions
                    .as_singleton()
                    .and_then(|v| info.of.get(&(package.clone(), v.to_string())))
                    .and_then(|deps| deps.get(dependency))
                    .map(ToString::to_string)
                    .unwrap_or_else(|| versions_text(dependency_versions));
                let who = match versions.as_singleton() {
                    Some(_) if package == ROOT => shown(package),
                    Some(v) => format!("{} {v}", shown(package)),
                    None => format!("{} ({})", shown(package), versions_text(versions)),
                };
                let verb = if package == ROOT {
                    "demande"
                } else {
                    "dépend de"
                };
                // Aucune version publiée ne satisfait la contrainte : lesquelles existent.
                let none = if *dependency_versions == Ranges::empty() {
                    let available = info.available.get(dependency).cloned().unwrap_or_default();
                    if available.is_empty() {
                        " (aucune version publiée)".to_owned()
                    } else {
                        let list: Vec<String> = available.iter().map(ToString::to_string).collect();
                        format!(", qui n'existe pas (disponibles : {})", list.join(", "))
                    }
                } else {
                    String::new()
                };
                facts.insert(format!(
                    "{who} {verb} {} {requirement}{none}",
                    shown(dependency)
                ));
            }
            External::Custom(package, _, message) => {
                facts.insert(format!("{} : {message}", shown(package)));
            }
        },
    }
}

/// Fichier de verrouillage : versions installées et empreintes de leurs archives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    /// Paquets, par nom.
    #[serde(default, rename = "package")]
    pub packages: BTreeMap<String, Locked>,
}

/// Paquet verrouillé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locked {
    /// Version installée.
    pub version: Version,
    /// Empreinte SHA-256 de son archive.
    pub sha256: String,
    /// Installé à la demande de l'utilisateur (sinon : dépendance d'un autre paquet).
    #[serde(default)]
    pub requested: bool,
}

/// Nom du fichier de verrouillage, dans le dossier des paquets.
pub const LOCK_FILE: &str = "packages.lock";

impl Lock {
    /// Lit le fichier de verrouillage ; absent : vide.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                toml::from_str(&text).map_err(|e| format!("{} : {}", path.display(), e.message()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{} : {error}", path.display())),
        }
    }

    /// Enregistre le fichier, de façon atomique.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = format!(
            "# Versions installées par CuprIDE : ne pas modifier à la main.\n{}",
            toml::to_string(self).map_err(|e| e.to_string())?
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let temporary = path.with_extension("lock.tmp");
        std::fs::write(&temporary, text)
            .and_then(|()| std::fs::rename(&temporary, path))
            .map_err(|e| format!("{} : {e}", path.display()))
    }

    /// Versions verrouillées, par nom.
    pub fn versions(&self) -> BTreeMap<String, Version> {
        self.packages
            .iter()
            .map(|(n, l)| (n.clone(), l.version.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Entry, write_index};

    fn release(version: &str, deps: &[(&str, &str)]) -> crate::registry::Release {
        let mut release = crate::registry::tests::release(version, "paquet");
        release.dependencies = deps
            .iter()
            .map(|(n, r)| ((*n).to_owned(), VersionReq::parse(r).unwrap()))
            .collect();
        release
    }

    /// Index de test : `entries` = (nom, versions et leurs dépendances).
    fn index(name: &str, entries: &[(&str, Vec<crate::registry::Release>)]) -> Index {
        let dir = std::env::temp_dir().join(format!("cupride-resolution-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        let entries: BTreeMap<String, Entry> = entries
            .iter()
            .map(|(n, r)| {
                (
                    (*n).to_owned(),
                    Entry {
                        releases: r.clone(),
                    },
                )
            })
            .collect();
        write_index(
            &dir.join("index"),
            &Default::default(),
            &BTreeMap::new(),
            &entries,
        )
        .unwrap();
        Index::update(
            &dir.join("cache"),
            &crate::registry::LocalIndex(dir.join("index")),
        )
        .unwrap()
        .0
    }

    fn request(name: &str, req: &str) -> (String, VersionReq) {
        (name.to_owned(), VersionReq::parse(req).unwrap())
    }

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions_les_plus_recentes_compatibles() {
        let index = index(
            "compatibles",
            &[
                (
                    "java",
                    vec![
                        release("1.0.0", &[("jvm", "^1")]),
                        release("2.0.0", &[("jvm", "^2")]),
                    ],
                ),
                (
                    "jvm",
                    vec![
                        release("1.4.0", &[]),
                        release("2.1.0", &[]),
                        release("3.0.0", &[]),
                    ],
                ),
                ("kotlin", vec![release("1.0.0", &[("jvm", "^1.2")])]),
            ],
        );
        let solved = resolve(&index, &[request("java", "*")], &BTreeMap::new()).unwrap();
        assert_eq!(
            solved,
            BTreeMap::from([
                ("java".to_owned(), v("2.0.0")),
                ("jvm".to_owned(), v("2.1.0"))
            ])
        );
        // Avec kotlin, qui veut jvm 1 : java 1.0.0, la plus récente qui s'entende.
        let solved = resolve(
            &index,
            &[request("java", "*"), request("kotlin", "*")],
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(solved["java"], v("1.0.0"));
        assert_eq!(solved["jvm"], v("1.4.0"));
        // Un paquet installé garde sa version.
        let locked = BTreeMap::from([("jvm".to_owned(), v("1.4.0"))]);
        let solved = resolve(&index, &[request("java", "*")], &locked).unwrap();
        assert_eq!(solved["java"], v("1.0.0"));
    }

    #[test]
    fn conflit_explique() {
        let index = index(
            "conflit",
            &[
                ("java", vec![release("2.0.0", &[("jvm", "^2")])]),
                ("kotlin", vec![release("1.0.0", &[("jvm", "^1")])]),
                ("jvm", vec![release("1.4.0", &[]), release("2.1.0", &[])]),
            ],
        );
        let error = resolve(
            &index,
            &[request("java", "*"), request("kotlin", "*")],
            &BTreeMap::new(),
        )
        .unwrap_err();
        let ResolveError::Conflict(text) = &error else {
            panic!("{error}");
        };
        assert!(
            text.contains("« java » 2.0.0 dépend de « jvm » ^2"),
            "{text}"
        );
        assert!(
            text.contains("« kotlin » 1.0.0 dépend de « jvm » ^1"),
            "{text}"
        );
        assert!(text.ends_with("à la fois."), "{text}");
    }

    #[test]
    fn version_absente_ou_paquet_inconnu() {
        let index = index("absente", &[("jvm", vec![release("1.0.0", &[])])]);
        let error = resolve(&index, &[request("jvm", "^5")], &BTreeMap::new()).unwrap_err();
        assert!(error.to_string().contains("disponibles : 1.0.0"), "{error}");
        assert_eq!(
            resolve(&index, &[request("cobol", "*")], &BTreeMap::new()),
            Err(ResolveError::Unknown("cobol".to_owned()))
        );
    }

    #[test]
    fn versions_retirees_ecartees() {
        let mut yanked = release("2.0.0", &[]);
        yanked.yanked = true;
        let index = index("retirees", &[("jvm", vec![release("1.0.0", &[]), yanked])]);
        let solved = resolve(&index, &[request("jvm", "*")], &BTreeMap::new()).unwrap();
        assert_eq!(solved["jvm"], v("1.0.0"));
    }

    #[test]
    fn fichier_de_verrouillage() {
        let path = std::env::temp_dir().join("cupride-verrou/packages.lock");
        let _ = std::fs::remove_file(&path);
        assert_eq!(Lock::load(&path).unwrap(), Lock::default());
        let mut lock = Lock::default();
        lock.packages.insert(
            "java".to_owned(),
            Locked {
                version: v("1.2.0"),
                sha256: "ab".to_owned(),
                requested: true,
            },
        );
        lock.save(&path).unwrap();
        let loaded = Lock::load(&path).unwrap();
        assert_eq!(loaded, lock);
        assert_eq!(loaded.versions()["java"], v("1.2.0"));
    }
}
