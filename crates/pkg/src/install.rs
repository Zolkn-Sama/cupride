//! Installation vérifiée : empreinte et signature de l'archive, extraction sûre dans un dossier
//! temporaire, puis mise en place atomique. Un paquet altéré, mal signé ou qui sortirait de son
//! dossier est refusé ; une installation ne laisse jamais d'état à moitié fait.
//!
//! ```text
//! packages/
//! └── java/
//!     ├── 0.2.0/          version installée (package.toml et ses fichiers)
//!     ├── 0.3.0/
//!     └── current         version active : « 0.3.0 »
//! ```

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use semver::Version;

use crate::manifest::{Kind, MANIFEST_FILE, PackageManifest};
use crate::registry::{Release, sha256_hex};

/// Fichier qui désigne la version active d'un paquet.
pub const CURRENT_FILE: &str = "current";

/// Taille maximale d'une archive décompressée.
const MAX_UNPACKED: u64 = 512 << 20;
/// Fichiers au plus dans une archive.
const MAX_FILES: usize = 20_000;

/// Refus d'un paquet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InstallError {
    /// L'archive ne correspond pas à l'empreinte de l'index : altérée en route ou sur le
    /// serveur.
    #[error("« {package} » : archive altérée (empreinte {actual}, attendue {expected})")]
    Digest {
        /// Paquet.
        package: String,
        /// Empreinte attendue.
        expected: String,
        /// Empreinte de l'archive reçue.
        actual: String,
    },
    /// Signature absente, invalide, ou d'une clé inconnue.
    #[error("« {package} » : signature refusée ({reason})")]
    Signature {
        /// Paquet.
        package: String,
        /// Raison.
        reason: String,
    },
    /// Contenu de l'archive refusé (chemin hors du paquet, lien, taille…).
    #[error("« {package} » : archive refusée ({reason})")]
    Archive {
        /// Paquet.
        package: String,
        /// Raison.
        reason: String,
    },
    /// Manifeste absent, invalide, ou qui ne correspond pas à l'index.
    #[error("« {package} » : manifeste refusé ({reason})")]
    Manifest {
        /// Paquet.
        package: String,
        /// Raison.
        reason: String,
    },
    /// Version retirée du registre.
    #[error("« {package} » {version} : version retirée ({reason})")]
    Yanked {
        /// Paquet.
        package: String,
        /// Version.
        version: Version,
        /// Raison.
        reason: String,
    },
    /// Écriture impossible dans le dossier des paquets.
    #[error("dossier des paquets : {0}")]
    Io(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim();
    if text.len() != 2 * N {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Clé d'un auteur, pour signer ses paquets.
#[derive(Debug)]
pub struct AuthorKey(SigningKey);

impl AuthorKey {
    /// Clé tirée de 32 octets secrets.
    pub fn from_secret(secret: [u8; 32]) -> Self {
        Self(SigningKey::from_bytes(&secret))
    }

    /// Clé secrète en hexadécimal, à garder privée.
    pub fn from_secret_hex(text: &str) -> Option<Self> {
        unhex::<32>(text).map(Self::from_secret)
    }

    /// Clé publique, en hexadécimal, à publier dans `keys.toml`.
    pub fn public_hex(&self) -> String {
        hex(self.0.verifying_key().as_bytes())
    }

    /// Signature de l'empreinte SHA-256 `sha256` (hexadécimal), en hexadécimal.
    pub fn sign(&self, sha256: &str) -> String {
        hex(&self.0.sign(sha256.as_bytes()).to_bytes())
    }
}

/// Vérifie qu'`archive` est bien celle de `release` : empreinte, puis signature par la clé
/// publique `public_key` (hexadécimal) de l'auteur.
pub fn verify(
    package: &str,
    release: &Release,
    archive: &[u8],
    public_key: Option<&str>,
) -> Result<(), InstallError> {
    if release.yanked {
        return Err(InstallError::Yanked {
            package: package.to_owned(),
            version: release.version.clone(),
            reason: release
                .yank_reason
                .clone()
                .unwrap_or_else(|| "sans raison donnée".to_owned()),
        });
    }
    let actual = sha256_hex(archive);
    if actual != release.sha256.to_lowercase() {
        return Err(InstallError::Digest {
            package: package.to_owned(),
            expected: release.sha256.clone(),
            actual,
        });
    }
    verify_signature(package, release, public_key)
}

/// Vérifie la signature de `release` (sur son empreinte) par la clé publique `public_key`
/// (hexadécimal) de l'auteur, sans l'archive : pour la revue de l'index.
pub fn verify_signature(
    package: &str,
    release: &Release,
    public_key: Option<&str>,
) -> Result<(), InstallError> {
    let refused = |reason: &str| InstallError::Signature {
        package: package.to_owned(),
        reason: reason.to_owned(),
    };
    let actual = release.sha256.to_lowercase();
    let key = public_key
        .ok_or_else(|| refused(&format!("clé « {} » inconnue du registre", release.key)))?;
    let key = unhex::<32>(key)
        .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
        .ok_or_else(|| refused("clé publique invalide"))?;
    let signature = unhex::<64>(&release.signature)
        .map(|bytes| Signature::from_bytes(&bytes))
        .ok_or_else(|| refused("signature mal formée"))?;
    key.verify(actual.as_bytes(), &signature)
        .map_err(|_| refused("ne correspond pas à la clé de l'auteur"))
}

/// Archive `.tar.gz` d'un dossier de paquet (fichiers dans l'ordre, dates et propriétaires
/// neutres : la même archive pour le même contenu).
pub fn pack(dir: &Path) -> Result<Vec<u8>, String> {
    let mut files = Vec::new();
    collect(dir, dir, &mut files)?;
    files.sort();
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let mut builder = tar::Builder::new(encoder);
    for relative in files {
        let path = dir.join(&relative);
        let bytes = std::fs::read(&path).map_err(|e| format!("{} : {e}", path.display()))?;
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        let name = relative.to_string_lossy().replace('\\', "/");
        builder
            .append_data(&mut header, name, bytes.as_slice())
            .map_err(|e| e.to_string())?;
    }
    builder
        .into_inner()
        .and_then(|encoder| encoder.finish())
        .map_err(|e| e.to_string())
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{} : {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_file() {
            files.push(
                path.strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_path_buf(),
            );
        }
    }
    Ok(())
}

/// Extrait `archive` dans `dest` (qui doit exister et être vide), en refusant tout ce qui
/// sortirait du dossier : chemins absolus ou avec `..`, liens, fichiers spéciaux, tailles
/// excessives.
fn unpack(package: &str, archive: &[u8], dest: &Path) -> Result<(), InstallError> {
    let refused = |reason: String| InstallError::Archive {
        package: package.to_owned(),
        reason,
    };
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut total = 0u64;
    let mut count = 0usize;
    for entry in tar.entries().map_err(|e| refused(e.to_string()))? {
        let mut entry = entry.map_err(|e| refused(e.to_string()))?;
        count += 1;
        if count > MAX_FILES {
            return Err(refused(format!("plus de {MAX_FILES} fichiers")));
        }
        let path = entry
            .path()
            .map_err(|e| refused(e.to_string()))?
            .into_owned();
        let safe = !path.as_os_str().is_empty()
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if !safe {
            return Err(refused(format!(
                "chemin hors du paquet : {}",
                path.display()
            )));
        }
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            std::fs::create_dir_all(dest.join(&path))
                .map_err(|e| InstallError::Io(e.to_string()))?;
            continue;
        }
        if !kind.is_file() {
            return Err(refused(format!(
                "{} : seuls les fichiers et dossiers sont permis (pas de liens)",
                path.display()
            )));
        }
        let size = entry.header().size().map_err(|e| refused(e.to_string()))?;
        total = total.saturating_add(size);
        if total > MAX_UNPACKED {
            return Err(refused(format!(
                "plus de {} Mio décompressés",
                MAX_UNPACKED >> 20
            )));
        }
        let target = dest.join(&path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| InstallError::Io(e.to_string()))?;
        }
        let mut bytes = Vec::with_capacity(size.min(1 << 20) as usize);
        entry
            .by_ref()
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| refused(e.to_string()))?;
        std::fs::write(&target, &bytes).map_err(|e| InstallError::Io(e.to_string()))?;
    }
    Ok(())
}

/// Paquet installé.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    /// Manifeste.
    pub manifest: PackageManifest,
    /// Dossier de la version active.
    pub dir: PathBuf,
    /// Versions présentes sur le disque (la précédente sert à `pkg rollback`).
    pub versions: Vec<Version>,
}

/// Paquet vérifié et extrait, prêt à être mis en place : ses permissions sont montrées avant.
#[derive(Debug)]
pub struct Prepared {
    /// Manifeste.
    pub manifest: PackageManifest,
    staging: PathBuf,
    target: PathBuf,
}

impl Prepared {
    /// Abandonne l'installation : rien n'est installé.
    pub fn abort(self) {
        let _ = std::fs::remove_dir_all(&self.staging);
    }
}

/// Paquets installés, dans le dossier de données de l'OS.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Paquets du dossier `root` (`<données>/packages`).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Dossier des paquets.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Vérifie `archive` (empreinte, signature) et l'extrait dans un dossier temporaire ; le
    /// manifeste doit correspondre à l'entrée de l'index. Rien n'est encore installé.
    pub fn prepare(
        &self,
        name: &str,
        release: &Release,
        archive: &[u8],
        public_key: Option<&str>,
    ) -> Result<Prepared, InstallError> {
        verify(name, release, archive, public_key)?;
        let io = |e: std::io::Error| InstallError::Io(e.to_string());
        std::fs::create_dir_all(&self.root).map_err(io)?;
        let staging = self.root.join(format!(
            ".installation-{name}-{}-{}",
            release.version,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(io)?;
        let result = unpack(name, archive, &staging).and_then(|()| {
            let refused = |reason: String| InstallError::Manifest {
                package: name.to_owned(),
                reason,
            };
            let text = std::fs::read_to_string(staging.join(MANIFEST_FILE))
                .map_err(|_| refused(format!("{MANIFEST_FILE} absent de l'archive")))?;
            let manifest = PackageManifest::parse(&text).map_err(|e| refused(e.to_string()))?;
            if manifest.name != name
                || manifest.version != release.version
                || manifest.kind != release.kind
            {
                return Err(refused(format!(
                    "l'archive contient {} {} ({}), l'index annonce {name} {} ({})",
                    manifest.name, manifest.version, manifest.kind, release.version, release.kind
                )));
            }
            if manifest.kind == Kind::Plugin
                && let Some(plugin) = manifest.plugin_toml()
            {
                std::fs::write(staging.join("plugin.toml"), plugin)
                    .map_err(|e| InstallError::Io(e.to_string()))?;
            }
            Ok(manifest)
        });
        match result {
            Ok(manifest) => Ok(Prepared {
                target: self.root.join(name).join(release.version.to_string()),
                manifest,
                staging,
            }),
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                Err(error)
            }
        }
    }

    /// Met en place un paquet préparé : son dossier de version, puis la version active, chacun
    /// par un renommage atomique.
    pub fn commit(&self, prepared: Prepared) -> Result<Installed, InstallError> {
        let io = |e: std::io::Error| InstallError::Io(e.to_string());
        let package_dir = prepared
            .target
            .parent()
            .ok_or_else(|| InstallError::Io("dossier sans parent".to_owned()))?
            .to_path_buf();
        std::fs::create_dir_all(&package_dir).map_err(io)?;
        if prepared.target.exists() {
            // Réinstallation de la même version : l'ancienne copie est remplacée.
            let old = package_dir.join(format!(".ancienne-{}", std::process::id()));
            std::fs::rename(&prepared.target, &old).map_err(io)?;
            std::fs::rename(&prepared.staging, &prepared.target).map_err(io)?;
            let _ = std::fs::remove_dir_all(&old);
        } else {
            std::fs::rename(&prepared.staging, &prepared.target).map_err(io)?;
        }
        self.set_current(&prepared.manifest.name, &prepared.manifest.version)?;
        self.get(&prepared.manifest.name)
            .ok_or_else(|| InstallError::Io("paquet installé introuvable".to_owned()))
    }

    /// Rend `version` (déjà présente) active pour le paquet `name`.
    pub fn set_current(&self, name: &str, version: &Version) -> Result<(), InstallError> {
        let dir = self.root.join(name);
        if !dir.join(version.to_string()).is_dir() {
            return Err(InstallError::Io(format!(
                "{name} {version} n'est pas installé"
            )));
        }
        let temporary = dir.join(format!(".{CURRENT_FILE}-{}", std::process::id()));
        std::fs::write(&temporary, version.to_string())
            .and_then(|()| std::fs::rename(&temporary, dir.join(CURRENT_FILE)))
            .map_err(|e| InstallError::Io(e.to_string()))
    }

    /// Paquet installé `name`.
    pub fn get(&self, name: &str) -> Option<Installed> {
        let dir = self.root.join(name);
        let current = std::fs::read_to_string(dir.join(CURRENT_FILE)).ok()?;
        let version = Version::parse(current.trim()).ok()?;
        let active = dir.join(version.to_string());
        let manifest =
            PackageManifest::parse(&std::fs::read_to_string(active.join(MANIFEST_FILE)).ok()?)
                .ok()?;
        let mut versions: Vec<Version> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(Result::ok)
            .filter(|e| e.path().join(MANIFEST_FILE).is_file())
            .filter_map(|e| Version::parse(&e.file_name().to_string_lossy()).ok())
            .collect();
        versions.sort();
        Some(Installed {
            manifest,
            dir: active,
            versions,
        })
    }

    /// Paquets installés, par nom.
    pub fn installed(&self) -> Vec<Installed> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        names.iter().filter_map(|n| self.get(n)).collect()
    }

    /// Désinstalle le paquet `name` (toutes ses versions) : `current` d'abord, pour qu'un
    /// arrêt en cours de route ne laisse pas un paquet actif à moitié supprimé.
    pub fn remove(&self, name: &str) -> Result<bool, InstallError> {
        let dir = self.root.join(name);
        if !dir.exists() {
            return Ok(false);
        }
        let _ = std::fs::remove_file(dir.join(CURRENT_FILE));
        let trash = self
            .root
            .join(format!(".suppression-{name}-{}", std::process::id()));
        std::fs::rename(&dir, &trash)
            .and_then(|()| std::fs::remove_dir_all(&trash))
            .map_err(|e| InstallError::Io(e.to_string()))?;
        Ok(true)
    }

    /// Supprime les versions de `name` autres que l'active et la précédente.
    pub fn prune(&self, name: &str) {
        let Some(installed) = self.get(name) else {
            return;
        };
        let current = installed.manifest.version.clone();
        let previous = installed
            .versions
            .iter()
            .filter(|v| **v < current)
            .max()
            .cloned();
        for version in &installed.versions {
            if *version != current && Some(version) != previous.as_ref() {
                let _ = std::fs::remove_dir_all(self.root.join(name).join(version.to_string()));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::registry::Release;

    pub(crate) fn key() -> AuthorKey {
        AuthorKey::from_secret([7; 32])
    }

    /// Dossier de paquet de thème `name` `version`.
    pub(crate) fn package_dir(name: &str, version: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "cupride-paquet-{name}-{version}-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nkind = \"theme\"\ndescription = \"Thème\"\nlicense = \"MIT\"\n\n[theme]\nfile = \"themes/t.toml\"\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("themes/t.toml"), "background = \"#000000\"\n").unwrap();
        dir
    }

    /// Archive signée et son entrée d'index.
    pub(crate) fn signed(name: &str, version: &str) -> (Vec<u8>, Release) {
        let dir = package_dir(name, version);
        let archive = pack(&dir).unwrap();
        let manifest =
            PackageManifest::parse(&std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap())
                .unwrap();
        let sha = sha256_hex(&archive);
        let release = Release::from_manifest(
            &manifest,
            &format!("{name}-{version}.tar.gz"),
            &sha,
            &key().sign(&sha),
            "ada",
            "2026-12-28",
            vec![],
        );
        (archive, release)
    }

    fn store(name: &str) -> Store {
        let root = std::env::temp_dir().join(format!("cupride-store-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        Store::new(root)
    }

    #[test]
    fn installation_verifiee_et_atomique() {
        let store = store("installation");
        let (archive, release) = signed("nuit", "1.0.0");
        let public = key().public_hex();
        // Archive identique d'un empaquetage à l'autre.
        assert_eq!(archive, signed("nuit", "1.0.0").0);
        let prepared = store
            .prepare("nuit", &release, &archive, Some(&public))
            .unwrap();
        assert_eq!(prepared.manifest.kind, Kind::Theme);
        // Préparé, pas encore installé.
        assert!(store.get("nuit").is_none());
        let installed = store.commit(prepared).unwrap();
        assert_eq!(installed.manifest.version, Version::new(1, 0, 0));
        assert!(installed.dir.join("themes/t.toml").is_file());
        // Une nouvelle version : la précédente reste disponible.
        let (archive, release) = signed("nuit", "1.1.0");
        let prepared = store
            .prepare("nuit", &release, &archive, Some(&public))
            .unwrap();
        let installed = store.commit(prepared).unwrap();
        assert_eq!(
            installed.versions,
            [Version::new(1, 0, 0), Version::new(1, 1, 0)]
        );
        store.set_current("nuit", &Version::new(1, 0, 0)).unwrap();
        assert_eq!(
            store.get("nuit").unwrap().manifest.version,
            Version::new(1, 0, 0)
        );
        assert_eq!(store.installed().len(), 1);
        assert!(store.remove("nuit").unwrap());
        assert!(store.get("nuit").is_none());
        assert!(!store.remove("nuit").unwrap());
        // Aucun dossier temporaire ne reste.
        let leftovers = std::fs::read_dir(store.root()).unwrap().count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn archive_alteree_ou_mal_signee() {
        let store = store("refus");
        let (archive, release) = signed("nuit", "1.0.0");
        let public = key().public_hex();
        let mut altered = archive.clone();
        let last = altered.len() - 10;
        altered[last] ^= 0xff;
        assert!(matches!(
            store.prepare("nuit", &release, &altered, Some(&public)),
            Err(InstallError::Digest { .. })
        ));
        // Signée par une autre clé.
        let other = AuthorKey::from_secret([9; 32]).public_hex();
        assert!(matches!(
            store.prepare("nuit", &release, &archive, Some(&other)),
            Err(InstallError::Signature { .. })
        ));
        // Clé inconnue du registre.
        assert!(matches!(
            store.prepare("nuit", &release, &archive, None),
            Err(InstallError::Signature { .. })
        ));
        // Signature d'une autre archive, empreinte remplacée dans l'index.
        let (other_archive, mut forged) = signed("nuit", "1.0.0");
        forged.sha256 = sha256_hex(b"autre chose");
        assert!(
            store
                .prepare("nuit", &forged, &other_archive, Some(&public))
                .is_err()
        );
        // Version retirée.
        let mut yanked = release.clone();
        yanked.yanked = true;
        assert!(matches!(
            store.prepare("nuit", &yanked, &archive, Some(&public)),
            Err(InstallError::Yanked { .. })
        ));
        assert!(store.get("nuit").is_none());
        assert_eq!(
            std::fs::read_dir(store.root())
                .map(|d| d.count())
                .unwrap_or(0),
            0
        );
    }

    /// Archive au contenu choisi, signée.
    fn crafted(entries: &[(&str, &[u8], tar::EntryType)]) -> (Vec<u8>, Release) {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (name, bytes, kind) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            // `set_path` refuse `..` : le nom est écrit directement dans l'en-tête.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_cksum();
            builder.append(&header, *bytes).unwrap();
        }
        let archive = builder.into_inner().unwrap().finish().unwrap();
        let (_, mut release) = signed("nuit", "1.0.0");
        release.sha256 = sha256_hex(&archive);
        release.signature = key().sign(&release.sha256);
        (archive, release)
    }

    #[test]
    fn contenu_hors_du_paquet_refuse() {
        let store = store("contenu");
        let public = key().public_hex();
        let manifest = std::fs::read(package_dir("nuit", "1.0.0").join(MANIFEST_FILE)).unwrap();
        let regular = tar::EntryType::Regular;
        for entries in [
            vec![
                ("package.toml", manifest.as_slice(), regular),
                ("../evade", b"x".as_slice(), regular),
            ],
            vec![
                ("package.toml", manifest.as_slice(), regular),
                ("/etc/evade", b"x".as_slice(), regular),
            ],
            vec![
                ("package.toml", manifest.as_slice(), regular),
                ("lien", b"".as_slice(), tar::EntryType::Symlink),
            ],
        ] {
            let (archive, release) = crafted(&entries);
            let error = store
                .prepare("nuit", &release, &archive, Some(&public))
                .unwrap_err();
            assert!(matches!(error, InstallError::Archive { .. }), "{error}");
        }
        assert!(!std::env::temp_dir().join("evade").exists());
        // Sans manifeste, ou un autre paquet que celui annoncé.
        let (archive, release) = crafted(&[("autre.txt", b"x", regular)]);
        assert!(matches!(
            store.prepare("nuit", &release, &archive, Some(&public)),
            Err(InstallError::Manifest { .. })
        ));
        let other = std::fs::read(package_dir("jour", "1.0.0").join(MANIFEST_FILE)).unwrap();
        let (archive, release) = crafted(&[("package.toml", other.as_slice(), regular)]);
        let error = store
            .prepare("nuit", &release, &archive, Some(&public))
            .unwrap_err();
        assert!(error.to_string().contains("jour"), "{error}");
        // Rien d'installé, rien de temporaire.
        assert_eq!(
            std::fs::read_dir(store.root())
                .map(|d| d.count())
                .unwrap_or(0),
            0
        );
    }

    #[test]
    fn versions_gardees_et_nettoyees() {
        let store = store("nettoyage");
        let public = key().public_hex();
        for version in ["1.0.0", "1.1.0", "1.2.0"] {
            let (archive, release) = signed("nuit", version);
            let prepared = store
                .prepare("nuit", &release, &archive, Some(&public))
                .unwrap();
            store.commit(prepared).unwrap();
        }
        store.prune("nuit");
        assert_eq!(
            store.get("nuit").unwrap().versions,
            [Version::new(1, 1, 0), Version::new(1, 2, 0)]
        );
    }
}
