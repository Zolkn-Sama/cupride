//! Statut des fichiers et branche courante.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gix::status::index_worktree::iter::Summary;

use crate::{Error, Repository, error};

/// État d'un fichier par rapport au dernier commit.
///
/// Un fichier ignoré n'a pas de statut : l'explorateur les repère avec les règles d'exclusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileStatus {
    /// Nouveau, jamais indexé.
    Untracked,
    /// Ajouté à l'index, absent du dernier commit.
    Added,
    /// Modifié (dans l'index ou dans le dossier de travail).
    Modified,
    /// Supprimé.
    Deleted,
    /// En conflit de fusion.
    Conflicted,
}

impl FileStatus {
    /// Lettre affichée à côté du nom (`U`, `A`, `M`, `D`, `C`).
    pub fn letter(self) -> char {
        match self {
            Self::Untracked => 'U',
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Deleted => 'D',
            Self::Conflicted => 'C',
        }
    }

    /// Nom, pour les messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Untracked => "non suivi",
            Self::Added => "ajouté",
            Self::Modified => "modifié",
            Self::Deleted => "supprimé",
            Self::Conflicted => "en conflit",
        }
    }

    /// Statut d'un fichier à la fois indexé (`self`) et changé dans le dossier de travail
    /// (`worktree`).
    fn combine(self, worktree: Self) -> Self {
        match (self, worktree) {
            (Self::Conflicted, _) | (_, Self::Conflicted) => Self::Conflicted,
            (_, Self::Deleted) => Self::Deleted,
            // Nouveau fichier indexé puis modifié : toujours nouveau pour le commit.
            (Self::Added, _) => Self::Added,
            (index, worktree) => index.max(worktree),
        }
    }
}

/// Où pointe HEAD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// Sur une branche.
    Branch(String),
    /// Sur une branche qui n'a pas encore de commit.
    Unborn(String),
    /// Détachée : l'identifiant court du commit.
    Detached(String),
}

impl std::fmt::Display for Head {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Branch(name) | Self::Unborn(name) => f.write_str(name),
            Self::Detached(id) => write!(f, "({id})"),
        }
    }
}

/// État d'un dépôt à un instant : branche et fichiers changés depuis le dernier commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    root: PathBuf,
    head: Head,
    /// Fichiers changés, par chemin relatif au dossier de travail.
    files: BTreeMap<PathBuf, FileStatus>,
    /// Changements indexés (index par rapport au dernier commit) : ce que validera un commit.
    staged: BTreeMap<PathBuf, FileStatus>,
}

impl Snapshot {
    /// Instantané fait de toutes pièces (tests, plugins).
    pub fn new(root: PathBuf, head: Head, files: BTreeMap<PathBuf, FileStatus>) -> Self {
        Self {
            root,
            head,
            files,
            staged: BTreeMap::new(),
        }
    }

    /// Changements indexés (chemins relatifs), ce que validera un commit.
    pub fn staged(&self) -> impl Iterator<Item = (&Path, FileStatus)> {
        self.staged.iter().map(|(p, s)| (p.as_path(), *s))
    }

    /// Dossier de travail.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Branche courante.
    pub fn head(&self) -> &Head {
        &self.head
    }

    /// Fichiers changés (chemins relatifs au dossier de travail), triés.
    pub fn files(&self) -> impl Iterator<Item = (&Path, FileStatus)> {
        self.files.iter().map(|(p, s)| (p.as_path(), *s))
    }

    /// Nombre de fichiers changés.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Aucun fichier changé.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Statut d'un fichier (chemin absolu) ; `None` s'il n'a pas changé ou est hors du dépôt.
    pub fn status(&self, path: &Path) -> Option<FileStatus> {
        self.files.get(path.strip_prefix(&self.root).ok()?).copied()
    }

    /// Statut d'un dossier (chemin absolu) : le plus important de ceux des fichiers qu'il
    /// contient, une suppression comptant comme une modification.
    pub fn directory_status(&self, dir: &Path) -> Option<FileStatus> {
        let relative = dir.strip_prefix(&self.root).ok()?;
        let inside = |path: &PathBuf| relative.as_os_str().is_empty() || path.starts_with(relative);
        self.files
            .range(relative.to_path_buf()..)
            .take_while(|(path, _)| inside(path))
            .filter(|(path, _)| path.as_path() != relative)
            .map(|(_, status)| match status {
                FileStatus::Deleted => FileStatus::Modified,
                other => *other,
            })
            .max()
    }
}

pub(crate) fn snapshot(repository: &Repository) -> Result<Snapshot, Error> {
    // Dépôt rouvert : l'index en cache de gix pourrait manquer une écriture faite dans la même
    // seconde (par l'IDE ou par un autre programme), à taille égale.
    let repo =
        gix::open(repository.repo.path()).unwrap_or_else(|_| repository.repo.to_thread_local());
    let head = head(&repo)?;
    let mut index: BTreeMap<PathBuf, FileStatus> = BTreeMap::new();
    let mut worktree: BTreeMap<PathBuf, FileStatus> = BTreeMap::new();
    let iter = repo
        .status(gix::progress::Discard)
        .map_err(error(Error::Status))?
        .untracked_files(gix::status::UntrackedFiles::Files)
        // Un renommage reste une suppression et un ajout : chaque chemin a son statut.
        .index_worktree_rewrites(None)
        .into_iter(None)
        .map_err(error(Error::Status))?;
    for item in iter {
        let item = item.map_err(error(Error::Status))?;
        match item {
            gix::status::Item::IndexWorktree(item) => {
                let status = match item.summary() {
                    Some(Summary::Added) => FileStatus::Untracked,
                    Some(Summary::IntentToAdd) => FileStatus::Added,
                    Some(Summary::Removed) => FileStatus::Deleted,
                    Some(Summary::Conflict) => FileStatus::Conflicted,
                    Some(Summary::Modified | Summary::TypeChange) => FileStatus::Modified,
                    Some(Summary::Renamed | Summary::Copied) => FileStatus::Untracked,
                    None => continue,
                };
                worktree.insert(path(item.rela_path()), status);
            }
            gix::status::Item::TreeIndex(change) => {
                use gix::diff::index::Change;
                let status = match &change {
                    Change::Addition { .. } => FileStatus::Added,
                    Change::Deletion { .. } => FileStatus::Deleted,
                    Change::Modification { .. } => FileStatus::Modified,
                    Change::Rewrite { .. } => FileStatus::Added,
                };
                index.insert(path(change.location()), status);
            }
        }
    }
    let staged = index.clone();
    for (path, status) in worktree {
        let combined = match index.get(&path) {
            Some(indexed) => indexed.combine(status),
            None => status,
        };
        index.insert(path, combined);
    }
    Ok(Snapshot {
        root: repository.root.clone(),
        head,
        files: index,
        staged,
    })
}

fn head(repo: &gix::Repository) -> Result<Head, Error> {
    let head = repo.head().map_err(error(Error::Repository))?;
    if let Some(name) = head.referent_name() {
        let name = name.shorten().to_string();
        return Ok(if head.is_unborn() {
            Head::Unborn(name)
        } else {
            Head::Branch(name)
        });
    }
    let id = head
        .id()
        .map(|id| id.shorten_or_id().to_string())
        .unwrap_or_default();
    Ok(Head::Detached(id))
}

/// Chemin Git (`/`, relatif) vers un chemin du système.
fn path(git: &gix::bstr::BStr) -> PathBuf {
    String::from_utf8_lossy(git).split('/').collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{FileStatus, Head};
    use crate::Repository;
    use crate::tests::{commit, git, repo};

    #[test]
    fn statut_et_branche() {
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        let repository = Repository::discover(&root).unwrap();
        let snapshot = repository.snapshot().unwrap();
        assert_eq!(snapshot.head(), &Head::Unborn("main".into()));
        commit(
            &root,
            &[
                ("garde.txt", "a\n"),
                ("modifie.txt", "a\n"),
                ("supprime.txt", "a\n"),
                ("src/lib.rs", "a\n"),
                (".gitignore", "cible/\n"),
            ],
        );
        fs::write(root.join("modifie.txt"), "b\n").unwrap();
        fs::remove_file(root.join("supprime.txt")).unwrap();
        fs::write(root.join("src/nouveau.rs"), "").unwrap();
        fs::write(root.join("indexe.txt"), "").unwrap();
        git(&root, &["add", "indexe.txt"]).unwrap();
        fs::write(root.join("indexe.txt"), "puis modifié").unwrap();
        fs::create_dir(root.join("cible")).unwrap();
        fs::write(root.join("cible/ignore.o"), "").unwrap();

        let snapshot = repository.snapshot().unwrap();
        assert_eq!(snapshot.head(), &Head::Branch("main".into()));
        assert_eq!(snapshot.head().to_string(), "main");
        let status = |name: &str| snapshot.status(&root.join(name));
        assert_eq!(status("garde.txt"), None);
        assert_eq!(status("modifie.txt"), Some(FileStatus::Modified));
        assert_eq!(status("supprime.txt"), Some(FileStatus::Deleted));
        assert_eq!(status("src/nouveau.rs"), Some(FileStatus::Untracked));
        assert_eq!(status("indexe.txt"), Some(FileStatus::Added));
        assert_eq!(status("cible/ignore.o"), None, "ignoré : pas de statut");
        assert_eq!(snapshot.len(), 4, "{snapshot:?}");
        // Dossiers : le statut le plus important de leur contenu.
        assert_eq!(
            snapshot.directory_status(&root.join("src")),
            Some(FileStatus::Untracked)
        );
        assert_eq!(snapshot.directory_status(&root), Some(FileStatus::Modified));
        assert_eq!(snapshot.directory_status(&root.join("cible")), None);
        // Préfixe de nom sans être un sous-dossier : « src2 » n'est pas dans « src ».
        fs::create_dir(root.join("sr")).unwrap();
        assert_eq!(snapshot.directory_status(&root.join("sr")), None);
    }

    #[test]
    fn tete_detachee() {
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        commit(&root, &[("a.txt", "a\n")]);
        commit(&root, &[("a.txt", "b\n")]);
        git(&root, &["checkout", "-q", "--detach", "HEAD~1"]).unwrap();
        let snapshot = Repository::discover(&root).unwrap().snapshot().unwrap();
        let Head::Detached(id) = snapshot.head() else {
            panic!("{:?}", snapshot.head())
        };
        assert!(id.len() >= 7, "{id}");
        assert!(snapshot.head().to_string().starts_with('('));
    }

    #[test]
    fn le_statut_n_ecrit_rien() {
        // L'IDE surveille `.git` : un calcul qui y écrirait se relancerait sans fin.
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        commit(&root, &[("a.txt", "a\n")]);
        // Fichier réécrit à l'identique : ses dates changent, pas son contenu.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(root.join("a.txt"), "a\n").unwrap();
        // Fichiers d'état de `.git` (HEAD, index…) : ceux que l'IDE suit. Les sous-dossiers
        // (`objects`) peuvent changer sous l'effet de Git lui-même (`gc --auto` après un commit).
        let listing = || {
            let mut entries: Vec<_> = fs::read_dir(root.join(".git"))
                .unwrap()
                .map(|e| e.unwrap())
                .filter(|e| e.file_type().unwrap().is_file())
                .map(|e| (e.file_name(), e.metadata().unwrap().modified().unwrap()))
                .collect();
            entries.sort();
            entries
        };
        let before = listing();
        let snapshot = Repository::discover(&root).unwrap().snapshot().unwrap();
        assert!(snapshot.is_empty(), "{snapshot:?}");
        assert_eq!(listing(), before);
    }

    #[test]
    fn combinaisons() {
        use FileStatus::*;
        assert_eq!(Added.combine(Modified), Added);
        assert_eq!(Modified.combine(Deleted), Deleted);
        assert_eq!(Modified.combine(Conflicted), Conflicted);
        assert_eq!(Deleted.combine(Untracked), Untracked.max(Deleted));
    }
}
