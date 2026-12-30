//! Nouvelles versions de CuprIDE (`[updates] check`).
//!
//! Au plus une fois par jour, une requête vers l'API publique des releases GitHub, en arrière-plan.
//! Elle n'envoie que ce que tout navigateur enverrait : aucun identifiant, aucune statistique
//! d'utilisation (l'en-tête `User-Agent` dit seulement `CuprIDE/<version>`). Rien n'est
//! téléchargé ni installé : une notification dit comment mettre à jour, par le gestionnaire de
//! paquets qui a installé CuprIDE s'il y en a un.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use semver::Version;

/// Dernière release publiée.
const LATEST: &str = "https://api.github.com/repos/Zolkn-Sama/cupride/releases/latest";

/// Page des releases, pour une installation à la main.
const RELEASES: &str = "https://github.com/Zolkn-Sama/cupride/releases";

/// Délai minimal entre deux vérifications automatiques.
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Fichier du dossier des données qui date la dernière vérification.
const STAMP: &str = "update-check";

/// Comment CuprIDE a été installé : décide de la façon de le mettre à jour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Install {
    /// AppImage (variable `APPIMAGE`).
    AppImage,
    /// Paquet du système, dans `/usr/bin` (AUR sous Arch).
    System,
    /// Cask Homebrew.
    Homebrew,
    /// Image disque, glissée dans Applications.
    Dmg,
    /// Installateur Windows ou winget.
    WindowsInstaller,
    /// Archive décompressée, ou compilé à la main.
    Manual,
}

impl Install {
    /// Mode d'installation d'après le chemin de l'exécutable. `exists` dit si un chemin existe
    /// (pour reconnaître Homebrew).
    pub(crate) fn detect(exe: &Path, appimage: bool, exists: impl Fn(&Path) -> bool) -> Self {
        if appimage {
            return Self::AppImage;
        }
        let text = exe.to_string_lossy().replace('\\', "/");
        if text.starts_with("/usr/bin/") {
            return Self::System;
        }
        if text.contains("/Caskroom/") || text.contains(".app/Contents/MacOS/") {
            let brew = [
                "/opt/homebrew/Caskroom/cupride",
                "/usr/local/Caskroom/cupride",
            ];
            return if text.contains("/Caskroom/") || brew.iter().any(|p| exists(Path::new(p))) {
                Self::Homebrew
            } else {
                Self::Dmg
            };
        }
        let lower = text.to_lowercase();
        if lower.contains("/programs/cupride/") || lower.contains("/program files/cupride/") {
            return Self::WindowsInstaller;
        }
        Self::Manual
    }

    /// Comment passer à `version`.
    pub(crate) fn advice(self, version: &Version) -> String {
        let how = match self {
            Self::AppImage => format!("télécharger la nouvelle AppImage : {RELEASES}"),
            Self::System => {
                "par le gestionnaire de paquets du système (Arch : paru -Syu cupride-bin)"
                    .to_owned()
            }
            Self::Homebrew => "brew upgrade --cask cupride".to_owned(),
            Self::Dmg => format!("télécharger la nouvelle image disque : {RELEASES}"),
            Self::WindowsInstaller => {
                "winget upgrade Zolkn-Sama.CuprIDE, ou l'installateur de la nouvelle version"
                    .to_owned()
            }
            Self::Manual => format!("télécharger la nouvelle version : {RELEASES}"),
        };
        format!("CuprIDE {version} est disponible : {how}")
    }
}

/// Version de la dernière release, d'après la réponse de l'API (`tag_name` : `vX.Y.Z`).
pub(crate) fn parse_latest(body: &[u8]) -> Result<Version, String> {
    let json: serde_json::Value =
        serde_json::from_slice(body).map_err(|e| format!("réponse illisible : {e}"))?;
    let tag = json
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or("réponse sans tag_name")?;
    Version::parse(tag.trim_start_matches('v')).map_err(|e| format!("version « {tag} » : {e}"))
}

/// Message à afficher : une version plus récente que `current`, sinon rien.
pub(crate) fn message(current: &Version, latest: &Version, install: Install) -> Option<String> {
    (latest > current).then(|| install.advice(latest))
}

/// La dernière vérification (datée par `stamp`) date de plus d'un jour.
pub(crate) fn due(stamp: &Path, now: SystemTime) -> bool {
    let Ok(modified) = std::fs::metadata(stamp).and_then(|m| m.modified()) else {
        return true;
    };
    now.duration_since(modified)
        .is_ok_and(|age| age >= INTERVAL)
}

/// Résultat d'une vérification : `Ok(Some(message))` si une nouvelle version existe.
pub(crate) type Outcome = Result<Option<String>, String>;

/// Vérification en arrière-plan.
#[derive(Debug, Default)]
pub(crate) struct UpdateCheck {
    done: Arc<Mutex<Option<Outcome>>>,
}

impl UpdateCheck {
    /// Lance la vérification si elle est due (ou avec `force`), dans un thread ; `wake` est
    /// appelé quand le résultat attend. Renvoie faux si rien n'a été lancé.
    pub(crate) fn start(
        &self,
        data_dir: Option<&Path>,
        force: bool,
        wake: impl Fn() + Send + 'static,
    ) -> bool {
        let stamp: Option<PathBuf> = data_dir.map(|d| d.join(STAMP));
        if !force && stamp.as_deref().is_some_and(|s| !due(s, SystemTime::now())) {
            return false;
        }
        let done = Arc::clone(&self.done);
        let spawned = std::thread::Builder::new()
            .name("cupride-mises-a-jour".to_owned())
            .spawn(move || {
                let result = cupride_pkg::download(LATEST)
                    .and_then(|body| parse_latest(&body))
                    .map(|latest| {
                        let current =
                            Version::parse(env!("CARGO_PKG_VERSION")).expect("version du paquet");
                        let exe = std::env::current_exe().unwrap_or_default();
                        let install = Install::detect(
                            &exe,
                            std::env::var_os("APPIMAGE").is_some(),
                            Path::exists,
                        );
                        message(&current, &latest, install)
                    });
                if let Some(stamp) = stamp {
                    let _ = stamp.parent().map(std::fs::create_dir_all);
                    let _ = std::fs::write(&stamp, "");
                }
                if let Ok(mut slot) = done.lock() {
                    *slot = Some(result);
                }
                wake();
            });
        spawned.is_ok()
    }

    /// Résultat arrivé : `Ok(Some(message))` si une nouvelle version existe.
    pub(crate) fn take(&self) -> Option<Outcome> {
        self.done.lock().ok()?.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_d_installation() {
        let none = |_: &Path| false;
        let detect = |p: &str| Install::detect(Path::new(p), false, none);
        assert_eq!(
            Install::detect(Path::new("/tmp/.mount/usr/bin/cupride"), true, none),
            Install::AppImage
        );
        assert_eq!(detect("/usr/bin/cupride"), Install::System);
        assert_eq!(
            detect("/opt/homebrew/Caskroom/cupride/1.0.0/CuprIDE.app/Contents/MacOS/cupride"),
            Install::Homebrew
        );
        assert_eq!(
            detect("/Applications/CuprIDE.app/Contents/MacOS/cupride"),
            Install::Dmg
        );
        assert_eq!(
            Install::detect(
                Path::new("/Applications/CuprIDE.app/Contents/MacOS/cupride"),
                false,
                |p| p == Path::new("/opt/homebrew/Caskroom/cupride"),
            ),
            Install::Homebrew,
            "lien vers l'application du cask"
        );
        assert_eq!(
            detect(r"C:\Users\a\AppData\Local\Programs\CuprIDE\cupride.exe"),
            Install::WindowsInstaller
        );
        assert_eq!(detect("/home/a/cupride-0.1.0/cupride"), Install::Manual);
    }

    #[test]
    fn nouvelle_version() {
        let body = br#"{"tag_name": "v0.3.1", "name": "CuprIDE 0.3.1"}"#;
        let latest = parse_latest(body).unwrap();
        assert_eq!(latest, Version::new(0, 3, 1));
        assert!(parse_latest(b"{}").is_err());
        assert!(parse_latest(b"pas du json").is_err());
        let current = Version::new(0, 3, 0);
        let text = message(&current, &latest, Install::Homebrew).unwrap();
        assert_eq!(
            text,
            "CuprIDE 0.3.1 est disponible : brew upgrade --cask cupride"
        );
        assert!(
            message(&latest, &latest, Install::Manual).is_none(),
            "à jour"
        );
        assert!(message(&Version::new(1, 0, 0), &latest, Install::Manual).is_none());
    }

    #[test]
    fn une_fois_par_jour() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = dir.path().join(STAMP);
        assert!(due(&stamp, SystemTime::now()), "jamais vérifié");
        std::fs::write(&stamp, "").unwrap();
        assert!(!due(&stamp, SystemTime::now()));
        assert!(due(
            &stamp,
            SystemTime::now() + INTERVAL + Duration::from_secs(1)
        ));
    }
}
