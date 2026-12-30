//! Git pour CuprIDE, en Rust pur avec `gix` : aucun programme `git` n'est lancé.
//!
//! - [`Repository`] : dépôt qui contient un dossier ; [`Repository::snapshot`] calcule l'état
//!   des fichiers ([`Snapshot`]) et la branche courante ([`Head`]). Le calcul parcourt le dossier
//!   de travail : il est fait en arrière-plan par l'IDE, jamais pendant la frappe ;
//! - [`Repository::head_text`] : contenu d'un fichier au dernier commit, base des marques de la
//!   gouttière ;
//! - [`Repository::stage_file`], [`Repository::stage_text`], [`Repository::unstage_file`] et
//!   [`Repository::commit`] : préparer et valider un commit ;
//! - [`Repository::file_history`] et [`Repository::blame`] : historique d'un fichier, commit
//!   de chaque ligne ;
//! - [`diff`] : changements ligne par ligne entre deux textes ([`diff::hunks`]) et vues des
//!   différences, unifiée ou côte à côte.

pub mod diff;
mod history;
mod index;
mod status;

pub use history::{Blame, CommitInfo};
pub use status::{FileStatus, Head, Snapshot};

/// `path`, changé sur le disque, peut changer le statut : tout fichier du dossier de travail, et
/// dans `.git` les fichiers d'état (HEAD, index, références), pas les objets ni les journaux, que
/// Git réécrit de lui-même.
pub fn affects_status(path: &std::path::Path) -> bool {
    let mut components = path.components().rev();
    let name = components.next().and_then(|c| c.as_os_str().to_str());
    let in_git = path.components().any(|c| c.as_os_str() == ".git");
    if !in_git {
        return true;
    }
    let parent_is_git = path.parent().and_then(|p| p.file_name()) == Some(".git".as_ref());
    parent_is_git
        && matches!(
            name,
            Some("HEAD" | "index" | "ORIG_HEAD" | "MERGE_HEAD" | "packed-refs" | "refs")
        )
}

use std::path::{Path, PathBuf};

/// Erreur de lecture d'un dépôt.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Le dépôt n'a pas pu être lu.
    #[error("dépôt Git illisible : {0}")]
    Repository(String),
    /// Le statut des fichiers n'a pas pu être calculé.
    #[error("statut Git impossible à calculer : {0}")]
    Status(String),
    /// Un objet (commit, arbre, contenu) n'a pas pu être lu.
    #[error("objet Git illisible : {0}")]
    Object(String),
    /// Le commit n'a pas pu être créé.
    #[error("commit impossible : {0}")]
    Commit(String),
}

fn error<E: std::fmt::Display>(kind: fn(String) -> Error) -> impl FnOnce(E) -> Error {
    move |e| kind(e.to_string())
}

/// Dépôt Git avec un dossier de travail. Partageable entre threads.
#[derive(Debug, Clone)]
pub struct Repository {
    repo: gix::ThreadSafeRepository,
    root: PathBuf,
}

impl Repository {
    /// Dépôt qui contient `path` (fichier ou dossier), en remontant les dossiers parents ;
    /// `None` hors de tout dépôt, ou pour un dépôt sans dossier de travail.
    pub fn discover(path: &Path) -> Option<Self> {
        let repo = gix::ThreadSafeRepository::discover(path).ok()?;
        let root = repo.work_dir()?.to_path_buf();
        // Chemins absolus et canoniques : ceux des documents le sont.
        let root = root.canonicalize().unwrap_or(root);
        Some(Self { repo, root })
    }

    /// Dossier de travail.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Chemin relatif au dossier de travail, avec des `/` ; `None` hors du dépôt.
    fn relative(&self, path: &Path) -> Option<String> {
        let path = path.strip_prefix(&self.root).ok()?;
        let parts: Vec<_> = path
            .components()
            .map(|c| c.as_os_str().to_str())
            .collect::<Option<_>>()?;
        Some(parts.join("/"))
    }

    /// Contenu de `path` (absolu) au dernier commit. `None` : fichier absent du commit (nouveau),
    /// dépôt sans commit, ou contenu qui n'est pas du texte UTF-8.
    pub fn head_text(&self, path: &Path) -> Result<Option<String>, Error> {
        let Some(relative) = self.relative(path) else {
            return Ok(None);
        };
        let repo = self.repo.to_thread_local();
        let tree = match repo.head_commit() {
            Ok(commit) => commit.tree().map_err(error(Error::Object))?,
            // Branche sans commit.
            Err(_) => return Ok(None),
        };
        let Some(entry) = tree
            .lookup_entry_by_path(&relative)
            .map_err(error(Error::Object))?
        else {
            return Ok(None);
        };
        if !entry.mode().is_blob() {
            return Ok(None);
        }
        let blob = entry.object().map_err(error(Error::Object))?;
        Ok(String::from_utf8(blob.data.clone()).ok())
    }

    /// Branche courante et statut des fichiers.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        status::snapshot(self)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    /// Dépôt de test, créé avec le programme `git` (les tests seulement) ; `None` si `git` est
    /// absent de la machine.
    pub(crate) fn repo() -> Option<tempfile::TempDir> {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"])?;
        git(dir.path(), &["config", "user.name", "Test"])?;
        git(dir.path(), &["config", "user.email", "test@example.com"])?;
        git(dir.path(), &["config", "commit.gpgsign", "false"])?;
        Some(dir)
    }

    pub(crate) fn git(dir: &Path, args: &[&str]) -> Option<()> {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .ok()?;
        assert!(status.success(), "git {args:?}");
        Some(())
    }

    pub(crate) fn commit(dir: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        git(dir, &["add", "-A"]).unwrap();
        git(dir, &["commit", "-q", "-m", "test"]).unwrap();
    }

    #[test]
    fn contenu_au_dernier_commit() {
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("src")).unwrap();
        let repo = super::Repository::discover(&root.join("src")).unwrap();
        assert_eq!(repo.root(), root);
        let file = root.join("src/a.txt");
        // Sans commit : rien.
        assert_eq!(repo.head_text(&file).unwrap(), None);
        commit(&root, &[("src/a.txt", "un\n")]);
        fs::write(&file, "deux\n").unwrap();
        assert_eq!(repo.head_text(&file).unwrap().as_deref(), Some("un\n"));
        assert_eq!(repo.head_text(&root.join("nouveau.txt")).unwrap(), None);
        assert_eq!(repo.head_text(Path::new("/ailleurs/a.txt")).unwrap(), None);
        // Contenu binaire : pas de texte.
        fs::write(root.join("b.bin"), [0xff, 0xfe, 0x00]).unwrap();
        commit(&root, &[]);
        assert_eq!(repo.head_text(&root.join("b.bin")).unwrap(), None);
    }

    #[test]
    fn changements_qui_comptent() {
        use super::affects_status;
        assert!(affects_status(Path::new("/p/src/main.rs")));
        assert!(affects_status(Path::new("/p/.git/HEAD")));
        assert!(affects_status(Path::new("/p/.git/index")));
        assert!(!affects_status(Path::new("/p/.git/objects")));
        assert!(!affects_status(Path::new("/p/.git/index.lock")));
        assert!(!affects_status(Path::new("/p/.git/logs/HEAD")));
    }

    #[test]
    fn hors_depot() {
        let dir = tempfile::tempdir().unwrap();
        assert!(super::Repository::discover(dir.path()).is_none());
    }
}
