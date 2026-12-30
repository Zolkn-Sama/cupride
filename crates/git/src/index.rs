//! Index (zone de préparation) et commits : indexer un fichier ou un contenu, retirer de l'index,
//! valider.

use std::path::Path;

use gix::bstr::{BStr, ByteSlice};
use gix::index::entry::{Flags, Mode, Stage, Stat};

use crate::{Error, Repository, error};

impl Repository {
    /// Contenu indexé de `path` (absolu) ; `None` : absent de l'index, ou pas du texte UTF-8.
    pub fn index_text(&self, path: &Path) -> Result<Option<String>, Error> {
        let Some(relative) = self.relative(path) else {
            return Ok(None);
        };
        let repo = self.repo.to_thread_local();
        let index = fresh_index(&repo);
        let Some(entry) = index.entry_by_path(relative.as_bytes().as_bstr()) else {
            return Ok(None);
        };
        let blob = repo.find_object(entry.id).map_err(error(Error::Object))?;
        Ok(String::from_utf8(blob.data.clone()).ok())
    }

    /// Indexe `path` (absolu) tel qu'il est sur le disque ; un fichier supprimé est retiré de
    /// l'index.
    pub fn stage_file(&self, path: &Path) -> Result<(), Error> {
        match std::fs::read(path) {
            Ok(bytes) => self.stage_bytes(path, &bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => self.remove_from_index(path),
            Err(e) => Err(Error::Object(format!("{} : {e}", path.display()))),
        }
    }

    /// Indexe `text` comme contenu de `path` (absolu), sans toucher au fichier : pour indexer
    /// une partie seulement de ses changements.
    pub fn stage_text(&self, path: &Path, text: &str) -> Result<(), Error> {
        self.stage_bytes(path, text.as_bytes())
    }

    /// Retire `path` (absolu) de l'index : l'index reprend son contenu du dernier commit, ou
    /// l'oublie s'il en est absent. Le fichier sur le disque ne change pas.
    pub fn unstage_file(&self, path: &Path) -> Result<(), Error> {
        let relative = self.relative_or_error(path)?;
        let repo = self.repo.to_thread_local();
        let head = match repo.head_commit() {
            Ok(commit) => {
                let tree = commit.tree().map_err(error(Error::Object))?;
                tree.lookup_entry_by_path(&relative)
                    .map_err(error(Error::Object))?
                    .map(|e| (e.object_id(), e.mode()))
            }
            Err(_) => None,
        };
        let Some((id, mode)) = head else {
            return self.remove_from_index(path);
        };
        let mode = Mode::from_bits(mode.value().into()).unwrap_or(Mode::FILE);
        self.edit_index(|index| {
            set_entry(
                index,
                relative.as_bytes().as_bstr(),
                id,
                mode,
                Stat::default(),
            );
            Ok(())
        })
    }

    /// Valide l'index : nouveau commit sur la branche courante, avec `message`. Renvoie
    /// l'identifiant court du commit. L'auteur est celui de la configuration de Git
    /// (`user.name`, `user.email`).
    pub fn commit(&self, message: &str) -> Result<String, Error> {
        let message = message.trim();
        if message.is_empty() {
            return Err(Error::Commit("message vide : commit abandonné".into()));
        }
        let repo = self.repo.to_thread_local();
        let index = fresh_index(&repo);
        if index
            .entries()
            .iter()
            .any(|e| e.stage() != Stage::Unconflicted)
        {
            return Err(Error::Commit("conflits à résoudre avant de valider".into()));
        }
        let empty = gix::ObjectId::empty_tree(repo.object_hash());
        let mut tree = repo.edit_tree(empty).map_err(error(Error::Object))?;
        for entry in index.entries() {
            let path = entry.path(&index);
            let kind = match entry.mode {
                Mode::FILE_EXECUTABLE => gix::objs::tree::EntryKind::BlobExecutable,
                Mode::SYMLINK => gix::objs::tree::EntryKind::Link,
                Mode::COMMIT => gix::objs::tree::EntryKind::Commit,
                _ => gix::objs::tree::EntryKind::Blob,
            };
            let path = path.to_str().map_err(error(Error::Object))?;
            tree.upsert(path, kind, entry.id)
                .map_err(error(Error::Object))?;
        }
        let tree = tree.write().map_err(error(Error::Object))?.detach();
        let parents: Vec<gix::ObjectId> = repo
            .head_id()
            .map(|id| vec![id.detach()])
            .unwrap_or_default();
        if let Ok(head) = repo.head_commit()
            && head.tree_id().map(|id| id.detach()).ok() == Some(tree)
        {
            return Err(Error::Commit(
                "rien à valider : l'index est celui du dernier commit".into(),
            ));
        }
        let id = repo
            .commit("HEAD", message, tree, parents)
            .map_err(|e| Error::Commit(e.to_string()))?;
        Ok(id.shorten_or_id().to_string())
    }

    fn stage_bytes(&self, path: &Path, bytes: &[u8]) -> Result<(), Error> {
        let relative = self.relative_or_error(path)?;
        let repo = self.repo.to_thread_local();
        let id = repo
            .write_blob(bytes)
            .map_err(error(Error::Object))?
            .detach();
        let metadata = gix::index::fs::Metadata::from_path_no_follow(path).ok();
        // Contenu du disque : sa date et sa taille, pour que le statut le sache à jour. Contenu
        // partiel : aucune, pour qu'il soit comparé octet par octet.
        let on_disk = std::fs::read(path).is_ok_and(|disk| disk == bytes);
        let stat = metadata
            .as_ref()
            .filter(|_| on_disk)
            .and_then(|m| Stat::from_fs(m).ok())
            .unwrap_or_default();
        let executable = metadata.as_ref().is_some_and(|m| m.is_executable());
        let mode = if executable {
            Mode::FILE_EXECUTABLE
        } else {
            Mode::FILE
        };
        self.edit_index(|index| {
            set_entry(index, relative.as_bytes().as_bstr(), id, mode, stat);
            Ok(())
        })
    }

    fn remove_from_index(&self, path: &Path) -> Result<(), Error> {
        let relative = self.relative_or_error(path)?;
        self.edit_index(|index| {
            index.remove_entries(|_, p, _| p == relative.as_bytes().as_bstr());
            Ok(())
        })
    }

    /// Modifie l'index et l'écrit.
    fn edit_index(
        &self,
        edit: impl FnOnce(&mut gix::index::File) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let repo = self.repo.to_thread_local();
        let mut index = fresh_index(&repo);
        edit(&mut index)?;
        // L'arbre en cache ne correspond plus aux entrées.
        index.remove_tree();
        index
            .write(
                gix::index::write::Options::default(),
                gix_fs::SharedPermissions::default(),
            )
            .map_err(|e| Error::Repository(e.to_string()))
    }

    pub(crate) fn relative_or_error(&self, path: &Path) -> Result<String, Error> {
        self.relative(path)
            .ok_or_else(|| Error::Repository(format!("{} est hors du dépôt", path.display())))
    }
}

/// Index lu sur le disque à l'instant, jamais celui que gix garde en cache : deux écritures
/// rapprochées de même taille peuvent avoir la même date, et le cache ne verrait pas la seconde.
/// Dépôt neuf : un index vide.
fn fresh_index(repo: &gix::Repository) -> gix::index::File {
    repo.open_index().unwrap_or_else(|_| {
        gix::index::File::from_state(
            gix::index::State::new(repo.object_hash()),
            repo.index_path(),
        )
    })
}

/// Remplace (ou ajoute) l'entrée sans conflit de `path`.
fn set_entry(index: &mut gix::index::File, path: &BStr, id: gix::ObjectId, mode: Mode, stat: Stat) {
    // Conflit résolu en indexant : les étapes 1 à 3 disparaissent.
    index.remove_entries(|_, p, e| p == path && e.stage() != Stage::Unconflicted);
    if let Some(entry) = index.entry_mut_by_path_and_stage(path, Stage::Unconflicted) {
        entry.id = id;
        entry.mode = mode;
        entry.stat = stat;
        return;
    }
    index.dangerously_push_entry(stat, id, Flags::empty(), mode, path);
    index.sort_entries();
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::tests::{commit, git, repo};
    use crate::{FileStatus, Repository};

    #[test]
    fn indexer_retirer_valider() {
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        commit(&root, &[("a.txt", "un\ndeux\n"), ("b.txt", "b\n")]);
        let repository = Repository::discover(&root).unwrap();
        let (a, b, c) = (root.join("a.txt"), root.join("b.txt"), root.join("c.txt"));
        fs::write(&a, "un\n2\n").unwrap();
        fs::write(&c, "nouveau\n").unwrap();
        fs::remove_file(&b).unwrap();

        repository.stage_file(&a).unwrap();
        repository.stage_file(&b).unwrap();
        repository.stage_file(&c).unwrap();
        assert_eq!(
            repository.index_text(&a).unwrap().as_deref(),
            Some("un\n2\n")
        );
        let snapshot = repository.snapshot().unwrap();
        assert_eq!(snapshot.status(&a), Some(FileStatus::Modified));
        assert_eq!(snapshot.status(&b), Some(FileStatus::Deleted));
        assert_eq!(snapshot.status(&c), Some(FileStatus::Added));

        // Retirer de l'index : l'index reprend le commit, le fichier ne change pas.
        repository.unstage_file(&c).unwrap();
        assert_eq!(repository.index_text(&c).unwrap(), None);
        assert_eq!(
            repository.snapshot().unwrap().status(&c),
            Some(FileStatus::Untracked)
        );
        repository.unstage_file(&a).unwrap();
        assert_eq!(
            repository.index_text(&a).unwrap().as_deref(),
            Some("un\ndeux\n")
        );
        assert_eq!(fs::read_to_string(&a).unwrap(), "un\n2\n");

        // Contenu partiel : indexé sans toucher au fichier.
        repository.stage_text(&a, "un\ndeux\ntrois\n").unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "un\n2\n");

        let id = repository
            .commit("  premier commit\n\ndepuis l'IDE\n")
            .unwrap();
        assert!(id.len() >= 7);
        assert_eq!(
            repository.head_text(&a).unwrap().as_deref(),
            Some("un\ndeux\ntrois\n")
        );
        assert_eq!(
            repository.head_text(&b).unwrap(),
            None,
            "suppression validée"
        );
        // Le programme git voit le même historique et un index cohérent.
        let log = std::process::Command::new("git")
            .args(["log", "-1", "--format=%s%n%b"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&log.stdout).trim(),
            "premier commit\ndepuis l'IDE"
        );
        git(&root, &["fsck", "--no-progress"]).unwrap();
        let diff = std::process::Command::new("git")
            .args(["diff", "--cached", "--name-only"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            diff.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&diff.stdout)
        );

        assert!(repository.commit("rien").is_err(), "rien à valider");
        assert!(repository.commit("  \n").is_err(), "message vide");
    }

    #[test]
    fn premier_commit_d_un_depot_neuf() {
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        let repository = Repository::discover(&root).unwrap();
        let file = root.join("src").join("main.rs");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "fn main() {}\n").unwrap();
        repository.stage_file(&file).unwrap();
        repository.commit("début").unwrap();
        assert_eq!(
            repository.head_text(&file).unwrap().as_deref(),
            Some("fn main() {}\n")
        );
        assert!(repository.snapshot().unwrap().is_empty());
    }
}
