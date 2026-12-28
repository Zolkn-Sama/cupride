//! Gestionnaire de paquets : les opérations complètes derrière les commandes `pkg …`.
//!
//! Chaque opération fait tout ou rien : l'installation résout les dépendances, télécharge et
//! vérifie toutes les archives, puis met les paquets en place et écrit `packages.lock`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use semver::{Version, VersionReq};

use crate::http::{download, source};
use crate::install::{InstallError, Installed, Prepared, Store};
use crate::manifest::Kind;
use crate::registry::{Index, RegistryError, Release, UpdateReport};
use crate::resolve::{LOCK_FILE, Lock, Locked, ResolveError, resolve};

/// Échec d'une opération.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManagerError {
    /// Index.
    #[error(transparent)]
    Registry(#[from] RegistryError),
    /// Résolution.
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    /// Installation.
    #[error(transparent)]
    Install(#[from] InstallError),
    /// Téléchargement.
    #[error("téléchargement de « {package} » : {reason}")]
    Download {
        /// Paquet.
        package: String,
        /// Raison.
        reason: String,
    },
    /// Le paquet n'est pas installé.
    #[error("« {0} » n'est pas installé")]
    NotInstalled(String),
    /// D'autres paquets installés en dépendent.
    #[error("« {package} » est nécessaire à : {}", dependents.join(", "))]
    Needed {
        /// Paquet.
        package: String,
        /// Paquets qui en dépendent.
        dependents: Vec<String>,
    },
    /// Pas de version précédente à reprendre.
    #[error("« {0} » n'a pas de version précédente installée")]
    NoPrevious(String),
    /// Demande mal écrite (`nom@version`).
    #[error("{0}")]
    Request(String),
    /// Fichier de verrouillage.
    #[error("{0}")]
    Lock(String),
}

/// Paquet d'une installation, et les permissions qu'il demande.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Nom.
    pub name: String,
    /// Version installée.
    pub version: Version,
    /// Version qu'il remplace, s'il était installé.
    pub previous: Option<Version>,
    /// Type.
    pub kind: Kind,
    /// Permissions déclarées (plugins).
    pub permissions: Vec<String>,
}

/// Installation vérifiée, prête à être mise en place après validation des permissions.
#[derive(Debug)]
pub struct Plan {
    /// Paquets à installer ou à changer de version.
    pub packages: Vec<Planned>,
    prepared: Vec<(Prepared, String, bool)>,
}

impl Plan {
    /// Permissions demandées, par paquet (ceux qui en demandent).
    pub fn permissions(&self) -> Vec<(&str, &[String])> {
        self.packages
            .iter()
            .filter(|p| !p.permissions.is_empty())
            .map(|p| (p.name.as_str(), p.permissions.as_slice()))
            .collect()
    }

    /// Abandonne l'installation : rien n'est installé.
    pub fn abort(self) {
        for (prepared, _, _) in self.prepared {
            prepared.abort();
        }
    }
}

/// Fiche d'un paquet : ce que dit l'index, et la version installée.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    /// Nom.
    pub name: String,
    /// Versions publiées, la plus récente d'abord.
    pub releases: Vec<Release>,
    /// Version installée et active.
    pub installed: Option<Version>,
}

/// Demande `nom` ou `nom@versions` (`java@^0.3`, `java@1.2.0`).
pub fn parse_request(text: &str) -> Result<(String, VersionReq), ManagerError> {
    let (name, requirement) = match text.split_once('@') {
        Some((name, req)) => (name, req),
        None => (text, "*"),
    };
    let requirement = VersionReq::parse(requirement)
        .map_err(|e| ManagerError::Request(format!("« {text} » : versions invalides ({e})")))?;
    Ok((name.to_owned(), requirement))
}

/// Paquet installé dont la version a été retirée du registre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawn {
    /// Paquet.
    pub name: String,
    /// Version installée, retirée.
    pub version: Version,
    /// Raison du retrait.
    pub reason: String,
    /// Version de remplacement.
    pub replacement: Option<Version>,
}

/// Gestionnaire de paquets.
#[derive(Debug, Clone)]
pub struct Manager {
    store: Store,
    cache: PathBuf,
    registry: String,
}

impl Manager {
    /// Paquets dans `root` (`<données>/packages`), index en cache dans `cache`, registre à
    /// l'adresse `registry`.
    pub fn new(root: impl Into<PathBuf>, cache: impl Into<PathBuf>, registry: &str) -> Self {
        Self {
            store: Store::new(root),
            cache: cache.into(),
            registry: registry.to_owned(),
        }
    }

    /// Paquets installés.
    pub fn store(&self) -> &Store {
        &self.store
    }

    fn lock_path(&self) -> PathBuf {
        self.store.root().join(LOCK_FILE)
    }

    /// Versions installées (`packages.lock`).
    pub fn lock(&self) -> Result<Lock, ManagerError> {
        Lock::load(&self.lock_path()).map_err(ManagerError::Lock)
    }

    /// Met à jour l'index depuis le registre (le cache sert hors ligne).
    pub fn update_index(&self) -> Result<(Index, UpdateReport), ManagerError> {
        Ok(Index::update(&self.cache, source(&self.registry).as_ref())?)
    }

    /// Index en cache, sans le mettre à jour.
    pub fn cached_index(&self) -> Result<Index, ManagerError> {
        Ok(Index::load(&self.cache)?)
    }

    /// Paquets qui correspondent à `query`.
    pub fn search(index: &Index, query: &str) -> Vec<(String, Release)> {
        index
            .search(query)
            .into_iter()
            .map(|(n, r)| (n.to_owned(), r.clone()))
            .collect()
    }

    /// Fiche du paquet `name`.
    pub fn info(&self, index: &Index, name: &str) -> Option<Info> {
        let installed = self.store.get(name).map(|i| i.manifest.version);
        let mut releases = index.package(name).map(|e| e.releases.clone());
        if releases.is_none() && installed.is_none() {
            return None;
        }
        if let Some(releases) = &mut releases {
            releases.sort_by(|a, b| b.version.cmp(&a.version));
        }
        Some(Info {
            name: name.to_owned(),
            releases: releases.unwrap_or_default(),
            installed,
        })
    }

    /// Prépare l'installation de `requests` et de leurs dépendances : résolution, puis
    /// téléchargement et vérification de chaque archive. Les paquets installés hors de
    /// `upgrade` gardent leur version. Rien n'est encore installé.
    pub fn plan(
        &self,
        index: &Index,
        requests: &[(String, VersionReq)],
        upgrade: &BTreeSet<String>,
    ) -> Result<Plan, ManagerError> {
        let lock = self.lock()?;
        let locked: BTreeMap<String, Version> = lock
            .versions()
            .into_iter()
            .filter(|(name, _)| !upgrade.contains(name) && !requests.iter().any(|(n, _)| n == name))
            .collect();
        // Les paquets à mettre à jour sont redemandés, en toute version.
        let mut wanted = requests.to_vec();
        for name in upgrade {
            if !wanted.iter().any(|(n, _)| n == name) && lock.packages.contains_key(name) {
                wanted.push((name.clone(), VersionReq::STAR));
            }
        }
        let resolution = resolve(index, &wanted, &locked)?;
        let requested: BTreeSet<&str> = requests.iter().map(|(n, _)| n.as_str()).collect();
        let mut plan = Plan {
            packages: Vec::new(),
            prepared: Vec::new(),
        };
        for (name, version) in resolution {
            let previous = self.store.get(&name).map(|i| i.manifest.version);
            if previous.as_ref() == Some(&version) {
                continue;
            }
            let release = index
                .package(&name)
                .and_then(|e| e.get(&version))
                .ok_or_else(|| ResolveError::Unknown(name.clone()))?;
            let url = index.archive_url(release);
            let archive = download(&url).map_err(|reason| ManagerError::Download {
                package: name.clone(),
                reason,
            });
            let archive = match archive {
                Ok(archive) => archive,
                Err(error) => {
                    plan.abort();
                    return Err(error);
                }
            };
            let key = index.keys.get(&release.key).map(String::as_str);
            let prepared = match self.store.prepare(&name, release, &archive, key) {
                Ok(prepared) => prepared,
                Err(error) => {
                    plan.abort();
                    return Err(error.into());
                }
            };
            plan.packages.push(Planned {
                name: name.clone(),
                version: version.clone(),
                previous,
                kind: release.kind,
                permissions: prepared.manifest.permissions(),
            });
            let was_requested = requested.contains(name.as_str())
                || lock.packages.get(&name).is_some_and(|l| l.requested);
            plan.prepared
                .push((prepared, release.sha256.clone(), was_requested));
        }
        Ok(plan)
    }

    /// Met en place une installation préparée (permissions validées), puis écrit
    /// `packages.lock`.
    pub fn commit(&self, plan: Plan) -> Result<Vec<Installed>, ManagerError> {
        let mut lock = self.lock()?;
        let mut installed = Vec::new();
        let mut pending = plan.prepared.into_iter();
        while let Some((prepared, sha256, requested)) = pending.next() {
            match self.store.commit(prepared) {
                Ok(package) => {
                    lock.packages.insert(
                        package.manifest.name.clone(),
                        Locked {
                            version: package.manifest.version.clone(),
                            sha256,
                            requested,
                        },
                    );
                    self.store.prune(&package.manifest.name);
                    installed.push(package);
                }
                Err(error) => {
                    for (rest, _, _) in pending {
                        rest.abort();
                    }
                    lock.save(&self.lock_path()).map_err(ManagerError::Lock)?;
                    return Err(error.into());
                }
            }
        }
        lock.save(&self.lock_path()).map_err(ManagerError::Lock)?;
        Ok(installed)
    }

    /// Désinstalle `name`, s'il n'est nécessaire à aucun autre paquet installé ; les
    /// dépendances qu'il était seul à utiliser, installées pour lui, partent aussi.
    pub fn remove(&self, name: &str) -> Result<Vec<String>, ManagerError> {
        let installed = self.store.installed();
        if !installed.iter().any(|i| i.manifest.name == name) {
            return Err(ManagerError::NotInstalled(name.to_owned()));
        }
        let dependents: Vec<String> = installed
            .iter()
            .filter(|i| i.manifest.dependencies.contains_key(name))
            .map(|i| i.manifest.name.clone())
            .collect();
        if !dependents.is_empty() {
            return Err(ManagerError::Needed {
                package: name.to_owned(),
                dependents,
            });
        }
        let mut lock = self.lock()?;
        let mut removed = vec![name.to_owned()];
        self.store.remove(name)?;
        lock.packages.remove(name);
        // Dépendances orphelines, installées seulement comme dépendances.
        loop {
            let installed = self.store.installed();
            let needed: BTreeSet<String> = installed
                .iter()
                .flat_map(|i| i.manifest.dependencies.keys().cloned())
                .collect();
            let orphan = installed.iter().find(|i| {
                let name = &i.manifest.name;
                !needed.contains(name) && lock.packages.get(name).is_some_and(|l| !l.requested)
            });
            let Some(orphan) = orphan else {
                break;
            };
            let orphan = orphan.manifest.name.clone();
            self.store.remove(&orphan)?;
            lock.packages.remove(&orphan);
            removed.push(orphan);
        }
        lock.save(&self.lock_path()).map_err(ManagerError::Lock)?;
        Ok(removed)
    }

    /// Revient à la version installée précédente de `name`.
    pub fn rollback(&self, name: &str) -> Result<(Version, Version), ManagerError> {
        let installed = self
            .store
            .get(name)
            .ok_or_else(|| ManagerError::NotInstalled(name.to_owned()))?;
        let current = installed.manifest.version.clone();
        let previous = installed
            .versions
            .iter()
            .filter(|v| **v < current)
            .max()
            .cloned()
            .ok_or_else(|| ManagerError::NoPrevious(name.to_owned()))?;
        self.store.set_current(name, &previous)?;
        let mut lock = self.lock()?;
        if let Some(locked) = lock.packages.get_mut(name) {
            locked.version = previous.clone();
        }
        lock.save(&self.lock_path()).map_err(ManagerError::Lock)?;
        Ok((current, previous))
    }

    /// Paquets installés, avec la version la plus récente de l'index quand elle est plus
    /// récente.
    pub fn list(&self, index: &Index) -> Vec<(Installed, Option<Version>)> {
        self.store
            .installed()
            .into_iter()
            .map(|package| {
                let newer = index
                    .package(&package.manifest.name)
                    .and_then(|e| e.latest())
                    .map(|r| r.version.clone())
                    .filter(|v| *v > package.manifest.version);
                (package, newer)
            })
            .collect()
    }

    /// Paquets installés dont la version active a été retirée du registre `index`, avec la
    /// raison et la version de remplacement (la plus récente non retirée).
    pub fn withdrawn(&self, index: &Index) -> Vec<Withdrawn> {
        self.store
            .installed()
            .into_iter()
            .filter_map(|package| {
                let entry = index.package(&package.manifest.name)?;
                let release = entry.get(&package.manifest.version)?;
                release.yanked.then(|| Withdrawn {
                    name: package.manifest.name.clone(),
                    version: package.manifest.version.clone(),
                    reason: release
                        .yank_reason
                        .clone()
                        .unwrap_or_else(|| "sans raison donnée".to_owned()),
                    replacement: entry.latest().map(|r| r.version.clone()),
                })
            })
            .collect()
    }

    /// Dossier d'un paquet installé (version active).
    pub fn dir(&self, name: &str) -> Option<PathBuf> {
        self.store.get(name).map(|i| i.dir)
    }

    /// Dossier des paquets.
    pub fn root(&self) -> &Path {
        self.store.root()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::pack;
    use crate::install::tests::key;
    use crate::manifest::{MANIFEST_FILE, PackageManifest};
    use crate::registry::{Entry, RegistryConfig, sha256_hex, write_index};

    /// Registre de test : paquets (nom, version, dépendances, permissions éventuelles).
    struct Fixture {
        root: PathBuf,
        entries: BTreeMap<String, Entry>,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("cupride-manager-{name}"));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("archives")).unwrap();
            Self {
                root,
                entries: BTreeMap::new(),
            }
        }

        /// Publie `name` `version`, qui dépend de `deps`.
        fn publish(&mut self, name: &str, version: &str, deps: &[(&str, &str)], plugin: bool) {
            let dir = self.root.join("sources").join(format!("{name}-{version}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let deps_text: String = deps
                .iter()
                .map(|(n, r)| format!("{n} = \"{r}\"\n"))
                .collect();
            let body = if plugin {
                "[plugin]\n[plugin.permissions]\nclipboard = true\n".to_owned()
            } else {
                std::fs::write(dir.join("t.toml"), "x = 1\n").unwrap();
                "[theme]\nfile = \"t.toml\"\n".to_owned()
            };
            let kind = if plugin { "plugin" } else { "theme" };
            let api = if plugin { "api = \"0.1.0\"\n" } else { "" };
            std::fs::write(
                dir.join(MANIFEST_FILE),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"{version}\"\nkind = \"{kind}\"\ndescription = \"{name}\"\nlicense = \"MIT\"\n{api}\n[dependencies]\n{deps_text}\n{body}"
                ),
            )
            .unwrap();
            let manifest =
                PackageManifest::parse(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap())
                    .unwrap();
            let archive = pack(&dir).unwrap();
            let file = format!("{name}-{version}.tar.gz");
            std::fs::write(self.root.join("archives").join(&file), &archive).unwrap();
            let sha = sha256_hex(&archive);
            let release = Release::from_manifest(
                &manifest,
                &file,
                &sha,
                &key().sign(&sha),
                "ada",
                "2026-12-28",
                manifest.permissions(),
            );
            self.entries
                .entry(name.to_owned())
                .or_default()
                .releases
                .push(release);
            let config = RegistryConfig {
                name: "test".to_owned(),
                archives: Some(self.root.join("archives").to_string_lossy().into_owned()),
            };
            let keys = BTreeMap::from([("ada".to_owned(), key().public_hex())]);
            write_index(&self.root.join("index"), &config, &keys, &self.entries).unwrap();
        }

        fn manager(&self) -> Manager {
            Manager::new(
                self.root.join("packages"),
                self.root.join("cache"),
                &self.root.join("index").to_string_lossy(),
            )
        }
    }

    fn install(manager: &Manager, request: &str) -> Vec<Installed> {
        let (index, _) = manager.update_index().unwrap();
        let plan = manager
            .plan(&index, &[parse_request(request).unwrap()], &BTreeSet::new())
            .unwrap();
        manager.commit(plan).unwrap()
    }

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn installer_avec_dependances_puis_supprimer() {
        let mut fixture = Fixture::new("installer");
        fixture.publish("couleurs", "1.0.0", &[], false);
        fixture.publish("nuit", "2.0.0", &[("couleurs", "^1")], false);
        fixture.publish("jour", "1.0.0", &[], false);
        let manager = fixture.manager();
        let installed = install(&manager, "nuit");
        let names: Vec<&str> = installed.iter().map(|i| i.manifest.name.as_str()).collect();
        assert_eq!(names, ["couleurs", "nuit"]);
        let lock = manager.lock().unwrap();
        assert!(lock.packages["nuit"].requested && !lock.packages["couleurs"].requested);
        // couleurs est nécessaire à nuit.
        assert!(matches!(
            manager.remove("couleurs"),
            Err(ManagerError::Needed { .. })
        ));
        // nuit parti, couleurs (dépendance seule) aussi.
        assert_eq!(manager.remove("nuit").unwrap(), ["nuit", "couleurs"]);
        assert!(manager.store().installed().is_empty());
        assert!(manager.lock().unwrap().packages.is_empty());
        assert!(matches!(
            manager.remove("nuit"),
            Err(ManagerError::NotInstalled(_))
        ));
    }

    #[test]
    fn mettre_a_jour_et_revenir_en_arriere() {
        let mut fixture = Fixture::new("maj");
        fixture.publish("nuit", "1.0.0", &[], false);
        let manager = fixture.manager();
        install(&manager, "nuit");
        fixture.publish("nuit", "1.1.0", &[], false);
        let (index, report) = manager.update_index().unwrap();
        assert_eq!(report.fetched, ["nuit"]);
        assert_eq!(
            manager.list(&index)[0].1,
            Some(v("1.1.0")),
            "mise à jour disponible"
        );
        // Sans mise à jour demandée, la version installée est gardée.
        let plan = manager.plan(&index, &[], &BTreeSet::new()).unwrap();
        assert!(plan.packages.is_empty());
        let plan = manager
            .plan(&index, &[], &BTreeSet::from(["nuit".to_owned()]))
            .unwrap();
        assert_eq!(plan.packages[0].previous, Some(v("1.0.0")));
        manager.commit(plan).unwrap();
        assert_eq!(
            manager.store().get("nuit").unwrap().manifest.version,
            v("1.1.0")
        );
        // Retour à la version précédente.
        assert_eq!(manager.rollback("nuit").unwrap(), (v("1.1.0"), v("1.0.0")));
        assert_eq!(
            manager.store().get("nuit").unwrap().manifest.version,
            v("1.0.0")
        );
        assert_eq!(manager.lock().unwrap().packages["nuit"].version, v("1.0.0"));
        assert!(matches!(
            manager.rollback("nuit"),
            Err(ManagerError::NoPrevious(_))
        ));
    }

    #[test]
    fn permissions_avant_installation_et_abandon() {
        let mut fixture = Fixture::new("permissions");
        fixture.publish("copieur", "1.0.0", &[], true);
        let manager = fixture.manager();
        let (index, _) = manager.update_index().unwrap();
        let plan = manager
            .plan(
                &index,
                &[parse_request("copieur").unwrap()],
                &BTreeSet::new(),
            )
            .unwrap();
        assert_eq!(
            plan.permissions(),
            [("copieur", &["clipboard".to_owned()][..])]
        );
        plan.abort();
        assert!(manager.store().get("copieur").is_none());
        // Installé : plugin.toml produit.
        let installed = install(&manager, "copieur@1");
        assert!(installed[0].dir.join("plugin.toml").is_file());
    }

    #[test]
    fn archive_alteree_rien_n_est_installe() {
        let mut fixture = Fixture::new("altere");
        fixture.publish("couleurs", "1.0.0", &[], false);
        fixture.publish("nuit", "1.0.0", &[("couleurs", "^1")], false);
        // L'archive de nuit est modifiée après publication.
        let path = fixture.root.join("archives/nuit-1.0.0.tar.gz");
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 5;
        bytes[last] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        let manager = fixture.manager();
        let (index, _) = manager.update_index().unwrap();
        let error = manager
            .plan(&index, &[parse_request("nuit").unwrap()], &BTreeSet::new())
            .unwrap_err();
        assert!(error.to_string().contains("altérée"), "{error}");
        // couleurs, préparé avant, n'est pas installé non plus.
        assert!(manager.store().installed().is_empty());
    }

    #[test]
    fn demandes_fiches_et_hors_ligne() {
        assert_eq!(parse_request("java").unwrap().1, VersionReq::STAR);
        assert!(parse_request("java@^0.3").unwrap().1.matches(&v("0.3.4")));
        assert!(parse_request("java@tout").is_err());
        let mut fixture = Fixture::new("fiches");
        fixture.publish("nuit", "1.0.0", &[], false);
        fixture.publish("nuit", "1.1.0", &[], false);
        let manager = fixture.manager();
        let (index, _) = manager.update_index().unwrap();
        let info = manager.info(&index, "nuit").unwrap();
        assert_eq!(info.releases[0].version, v("1.1.0"));
        assert_eq!(info.installed, None);
        assert!(manager.info(&index, "absent").is_none());
        assert_eq!(Manager::search(&index, "nuit").len(), 1);
        // Registre parti : l'index en cache suffit pour réinstaller depuis le cache d'archives…
        let offline = Manager::new(
            fixture.root.join("packages"),
            fixture.root.join("cache"),
            "/registre/disparu",
        );
        let (index, report) = offline.update_index().unwrap();
        assert!(report.offline.is_some());
        assert_eq!(Manager::search(&index, "").len(), 1);
    }
}
