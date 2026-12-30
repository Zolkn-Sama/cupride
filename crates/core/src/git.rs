//! Git dans l'éditeur : statut des fichiers, branche courante, changements de chaque document
//! depuis le dernier commit.
//!
//! Le calcul du statut parcourt le dossier de travail : il ne se fait jamais dans le thread de
//! l'interface. Le noyau prépare une demande ([`Editor::take_git_request`]) quand quelque chose
//! a pu changer (projet ouvert, document ouvert ou enregistré, `git refresh`) ; l'interface
//! l'exécute en arrière-plan ([`GitRequest::run`]) et rend le résultat
//! ([`Editor::apply_git`]). Les blocs de changements d'un document, eux, sont recalculés à
//! chaque modification de son texte ([`Editor::sync_git`]) : c'est une simple différence entre
//! deux textes, bornée dans le temps.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use cupride_git::diff::{ChangeKind, Hunk};
pub use cupride_git::{FileStatus, Head, Repository, Snapshot, affects_status};

use crate::editor::Editor;

/// État Git de l'éditeur.
#[derive(Debug, Default)]
pub struct Git {
    repository: Option<Repository>,
    /// Chemin à partir duquel le dépôt a été cherché : il est recherché si ce chemin change.
    searched: Option<PathBuf>,
    snapshot: Option<Arc<Snapshot>>,
    /// Contenu au dernier commit de chaque document (chemin absolu) ; `None` : absent du commit.
    bases: HashMap<PathBuf, Option<Arc<str>>>,
    /// Blocs de changements de chaque document, avec la révision du texte et la base utilisées.
    hunks: HashMap<PathBuf, Hunks>,
    /// Enregistrements déjà vus de chaque document : un enregistrement change le statut.
    saves: HashMap<PathBuf, u64>,
    /// Une demande est à préparer.
    wanted: bool,
    /// Une demande est en cours : la suivante attend son résultat.
    running: bool,
    /// Augmente à chaque changement visible (statut, branche, blocs).
    generation: u64,
    /// Document où s'écrit le message du prochain commit (`git commit`).
    pub(crate) message_document: Option<crate::editor::DocumentId>,
}

#[derive(Debug, Clone)]
struct Hunks {
    revision: u64,
    base: Arc<str>,
    hunks: Arc<[Hunk]>,
}

impl Git {
    /// Dépôt du projet, s'il y en a un.
    pub fn repository(&self) -> Option<&Repository> {
        self.repository.as_ref()
    }

    /// Dernier état calculé du dépôt.
    pub fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        self.snapshot.as_ref()
    }

    /// Branche courante.
    pub fn head(&self) -> Option<&Head> {
        self.snapshot.as_deref().map(Snapshot::head)
    }

    /// Statut d'un fichier (chemin absolu).
    pub fn status(&self, path: &Path) -> Option<FileStatus> {
        self.snapshot.as_deref()?.status(path)
    }

    /// Blocs de changements du document `path` depuis le dernier commit ; vide si le fichier
    /// n'est pas suivi ou n'a pas changé.
    pub fn hunks(&self, path: &Path) -> &[Hunk] {
        self.hunks.get(path).map_or(&[], |h| &h.hunks)
    }

    /// Contenu de `path` au dernier commit, s'il est connu.
    pub fn base(&self, path: &Path) -> Option<&str> {
        self.bases.get(path)?.as_deref()
    }

    /// Augmente à chaque changement visible : l'interface redessine quand il change.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// Travail à faire en arrière-plan : statut du dépôt et contenu au dernier commit des documents.
#[derive(Debug, Clone)]
pub struct GitRequest {
    repository: Repository,
    paths: Vec<PathBuf>,
}

/// Résultat d'une [`GitRequest`].
#[derive(Debug)]
pub struct GitUpdate {
    root: PathBuf,
    snapshot: Result<Snapshot, String>,
    bases: Vec<(PathBuf, Option<String>)>,
}

impl GitRequest {
    /// Calcule le statut et lit les contenus : à appeler hors du thread de l'interface.
    pub fn run(self) -> GitUpdate {
        let snapshot = self.repository.snapshot().map_err(|e| e.to_string());
        let bases = self
            .paths
            .into_iter()
            .map(|path| {
                let text = self.repository.head_text(&path).unwrap_or_else(|error| {
                    tracing::debug!("{}: {error}", path.display());
                    None
                });
                (path, text)
            })
            .collect();
        GitUpdate {
            root: self.repository.root().to_path_buf(),
            snapshot,
            bases,
        }
    }
}

impl Editor {
    /// État Git.
    pub fn git(&self) -> &Git {
        &self.git
    }

    /// Demande un nouveau calcul du statut (fichiers changés hors de l'IDE, retour du focus…).
    pub fn request_git_refresh(&mut self) {
        self.git.wanted = true;
    }

    /// Prochaine demande à exécuter en arrière-plan, s'il y en a une et qu'aucune n'est en
    /// cours. Cherche d'abord le dépôt du projet (ou, sans projet, du document actif).
    pub fn take_git_request(&mut self) -> Option<GitRequest> {
        if !self.git.wanted || self.git.running {
            return None;
        }
        self.git.wanted = false;
        let start = self.project().map(Path::to_path_buf).or_else(|| {
            self.active_document()
                .and_then(|d| d.path())
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })?;
        if self.git.searched.as_ref() != Some(&start) {
            self.git.searched = Some(start.clone());
            let repository = Repository::discover(&start);
            if repository.as_ref().map(Repository::root)
                != self.git.repository.as_ref().map(Repository::root)
            {
                self.git.repository = repository;
                self.git.snapshot = None;
                self.git.bases.clear();
                self.git.hunks.clear();
                self.git.generation += 1;
            }
        }
        let repository = self.git.repository.clone()?;
        let paths = self
            .documents()
            .filter_map(|(_, d)| d.path())
            .filter(|p| p.starts_with(repository.root()))
            .map(Path::to_path_buf)
            .collect();
        self.git.running = true;
        Some(GitRequest { repository, paths })
    }

    /// Prend en compte le résultat d'une demande.
    pub fn apply_git(&mut self, update: GitUpdate) {
        self.git.running = false;
        if self.git.repository.as_ref().map(Repository::root) != Some(update.root.as_path()) {
            return;
        }
        match update.snapshot {
            Ok(snapshot) => {
                if self.git.snapshot.as_deref() != Some(&snapshot) {
                    self.git.snapshot = Some(Arc::new(snapshot));
                    self.git.generation += 1;
                }
            }
            Err(error) => tracing::warn!("{error}"),
        }
        for (path, text) in update.bases {
            self.git.bases.insert(path, text.map(Arc::from));
        }
        self.sync_git();
    }

    /// Tient à jour les blocs de changements des documents modifiés ; prépare une demande pour
    /// un document ouvert ou enregistré. À appeler après chaque commande.
    pub fn sync_git(&mut self) {
        let Some(root) = self.git.repository.as_ref().map(|r| r.root().to_path_buf()) else {
            // Pas encore de dépôt : le chercher dès qu'un document a un fichier.
            if self.git.searched.is_none()
                && (self.project().is_some() || self.documents().any(|(_, d)| d.path().is_some()))
            {
                self.git.wanted = true;
            }
            return;
        };
        let mut changed = false;
        let mut wanted = false;
        let mut open = Vec::new();
        for (_, document) in self.documents.iter() {
            let Some(path) = document.path().filter(|p| p.starts_with(&root)) else {
                continue;
            };
            open.push(path.to_path_buf());
            let saves = document.save_count();
            if self.git.saves.insert(path.to_path_buf(), saves) != Some(saves) {
                wanted = true;
            }
            let Some(base) = self.git.bases.get(path) else {
                wanted = true;
                continue;
            };
            let Some(base) = base.clone() else {
                changed |= self.git.hunks.remove(path).is_some();
                continue;
            };
            let revision = document.revision();
            let current = self.git.hunks.get(path);
            if current.is_some_and(|h| h.revision == revision && Arc::ptr_eq(&h.base, &base)) {
                continue;
            }
            let hunks: Arc<[Hunk]> =
                cupride_git::diff::hunks(&base, &document.buffer().to_string()).into();
            if current.is_none_or(|h| h.hunks != hunks) {
                changed = true;
            }
            self.git.hunks.insert(
                path.to_path_buf(),
                Hunks {
                    revision,
                    base,
                    hunks,
                },
            );
        }
        // Documents fermés : oubliés.
        let before = self.git.hunks.len();
        self.git.hunks.retain(|p, _| open.contains(p));
        self.git.bases.retain(|p, _| open.contains(p));
        self.git.saves.retain(|p, _| open.contains(p));
        changed |= self.git.hunks.len() != before;
        if changed {
            self.git.generation += 1;
        }
        if wanted {
            self.git.wanted = true;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::{ChangeKind, FileStatus, Head};
    use crate::editor::Editor;

    /// Dépôt de test, avec un commit ; `None` si le programme `git` est absent.
    pub(crate) fn repo(files: &[(&str, &str)]) -> Option<tempfile::TempDir> {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .output()
                .ok()
                .filter(|o| o.status.success())
        };
        git(&["init", "-q", "-b", "main"])?;
        // Identité propre au dépôt : les commits de l'IDE la lisent dans la configuration.
        git(&["config", "user.name", "Test"])?;
        git(&["config", "user.email", "test@example.com"])?;
        git(&["config", "commit.gpgsign", "false"])?;
        for (name, text) in files {
            fs::write(dir.path().join(name), text).unwrap();
        }
        git(&["add", "-A"])?;
        git(&["commit", "-q", "-m", "test"])?;
        Some(dir)
    }

    /// Exécute les demandes en attente, comme l'interface le ferait en arrière-plan.
    pub(crate) fn settle(editor: &mut Editor) {
        editor.sync_git();
        while let Some(request) = editor.take_git_request() {
            let update = request.run();
            editor.apply_git(update);
        }
    }

    #[test]
    fn statut_branche_et_blocs() {
        let Some(dir) = repo(&[("a.txt", "un\ndeux\ntrois\n"), ("b.txt", "b\n")]) else {
            return;
        };
        let root = dir.path().canonicalize().unwrap();
        let mut e = Editor::new();
        e.set_project(&root).unwrap();
        settle(&mut e);
        assert_eq!(e.git().head(), Some(&Head::Branch("main".into())));
        assert!(e.git().snapshot().unwrap().is_empty());

        let a = root.join("a.txt");
        e.open(&a).unwrap();
        settle(&mut e);
        assert_eq!(e.git().base(&a), Some("un\ndeux\ntrois\n"));
        assert!(e.git().hunks(&a).is_empty());

        // Une modification : bloc recalculé tout de suite, sans passer par l'arrière-plan.
        e.execute("edit insert 'zéro\n'").unwrap();
        let generation = e.git().generation();
        e.sync_git();
        assert!(e.git().generation() > generation);
        let hunks = e.git().hunks(&a);
        assert_eq!(hunks.len(), 1);
        assert_eq!(
            (hunks[0].kind, hunks[0].lines.clone()),
            (ChangeKind::Added, 0..1)
        );
        // Pas encore enregistré : le statut n'a pas changé.
        assert_eq!(e.git().status(&a), None);
        e.execute("file save").unwrap();
        settle(&mut e);
        assert_eq!(e.git().status(&a), Some(FileStatus::Modified));

        // Fichier hors de l'IDE : vu au prochain rafraîchissement.
        fs::write(root.join("c.txt"), "").unwrap();
        e.request_git_refresh();
        settle(&mut e);
        assert_eq!(
            e.git().status(&root.join("c.txt")),
            Some(FileStatus::Untracked)
        );
    }

    #[test]
    fn sans_depot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("a.txt");
        fs::write(&path, "a").unwrap();
        let mut e = Editor::new();
        e.open(&path).unwrap();
        settle(&mut e);
        assert!(e.git().repository().is_none());
        assert!(e.git().head().is_none());
        assert!(e.git().hunks(Path::new(&path)).is_empty());
    }
}
