//! Historique d'un fichier et annotation de ses lignes (blame).

use std::path::Path;

use gix::bstr::ByteSlice;

use crate::{Error, Repository, error};

/// Commit, tel qu'il est affiché.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    /// Identifiant court.
    pub id: String,
    /// Auteur.
    pub author: String,
    /// Date de l'auteur, `AAAA-MM-JJ` (UTC).
    pub date: String,
    /// Première ligne du message.
    pub summary: String,
}

/// Annotation d'un fichier : pour chaque ligne de sa version au dernier commit, le commit qui
/// l'a introduite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blame {
    /// Commits cités, sans doublon.
    pub commits: Vec<CommitInfo>,
    /// Pour chaque ligne, l'indice de son commit dans `commits`.
    pub lines: Vec<usize>,
    /// Texte du fichier au dernier commit.
    pub text: String,
}

impl Repository {
    /// Commits qui ont changé `path` (absolu), du plus récent au plus ancien, `limit` au plus.
    pub fn file_history(&self, path: &Path, limit: usize) -> Result<Vec<CommitInfo>, Error> {
        let relative = self.relative_or_error(path)?;
        let repo = self.repo.to_thread_local();
        let Ok(head) = repo.head_id() else {
            return Ok(Vec::new());
        };
        let blob_at = |commit: &gix::Commit<'_>| -> Result<Option<gix::ObjectId>, Error> {
            let tree = commit.tree().map_err(error(Error::Object))?;
            Ok(tree
                .lookup_entry_by_path(&relative)
                .map_err(error(Error::Object))?
                .map(|e| e.object_id()))
        };
        let mut history = Vec::new();
        let walk = repo
            .rev_walk([head.detach()])
            .all()
            .map_err(error(Error::Object))?;
        for info in walk {
            let info = info.map_err(error(Error::Object))?;
            let commit = info.object().map_err(error(Error::Object))?;
            let blob = blob_at(&commit)?;
            if blob.is_none() {
                continue;
            }
            // Changé par ce commit : différent de chacun de ses parents (ou sans parent).
            let mut changed = true;
            for parent in commit.parent_ids() {
                let parent = parent.object().map_err(error(Error::Object))?.into_commit();
                if blob_at(&parent)? == blob {
                    changed = false;
                    break;
                }
            }
            if changed {
                history.push(info_of(&commit)?);
                if history.len() >= limit {
                    break;
                }
            }
        }
        Ok(history)
    }

    /// Annotation de `path` (absolu) dans sa version du dernier commit.
    pub fn blame(&self, path: &Path) -> Result<Blame, Error> {
        let relative = self.relative_or_error(path)?;
        let repo = self.repo.to_thread_local();
        let head = repo
            .head_id()
            .map_err(|_| Error::Object("aucun commit".into()))?;
        let outcome = repo
            .blame_file(
                relative.as_bytes().as_bstr(),
                head.detach(),
                gix::repository::blame_file::Options {
                    diff_algorithm: None,
                    ranges: gix::blame::BlameRanges::WholeFile,
                    since: None,
                    rewrites: Some(gix::diff::Rewrites::default()),
                },
            )
            .map_err(error(Error::Object))?;
        let text = String::from_utf8(outcome.blob.clone())
            .map_err(|_| Error::Object("contenu qui n'est pas du texte UTF-8".into()))?;
        let mut ids: Vec<gix::ObjectId> = Vec::new();
        let mut lines = vec![0; text.split_inclusive('\n').count()];
        for entry in &outcome.entries {
            let index = match ids.iter().position(|id| *id == entry.commit_id) {
                Some(index) => index,
                None => {
                    ids.push(entry.commit_id);
                    ids.len() - 1
                }
            };
            let start = entry.start_in_blamed_file as usize;
            let end = (start + entry.len.get() as usize).min(lines.len());
            for line in &mut lines[start.min(end)..end] {
                *line = index;
            }
        }
        let commits = ids
            .into_iter()
            .map(|id| {
                let commit = repo.find_commit(id).map_err(error(Error::Object))?;
                info_of(&commit)
            })
            .collect::<Result<_, _>>()?;
        Ok(Blame {
            commits,
            lines,
            text,
        })
    }
}

fn info_of(commit: &gix::Commit<'_>) -> Result<CommitInfo, Error> {
    let author = commit.author().map_err(error(Error::Object))?;
    let seconds = author.time().map(|t| t.seconds).unwrap_or_default();
    let message = commit.message_raw_sloppy();
    Ok(CommitInfo {
        id: commit.id().shorten_or_id().to_string(),
        author: author.name.to_str_lossy().into_owned(),
        date: date(seconds),
        summary: message
            .lines()
            .next()
            .map(|l| l.to_str_lossy().trim().to_owned())
            .unwrap_or_default(),
    })
}

/// Date `AAAA-MM-JJ` (UTC) d'un instant en secondes depuis 1970 (algorithme des jours civils).
fn date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::Repository;
    use crate::tests::{commit, repo};

    #[test]
    fn dates() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(951_782_400), "2000-02-29");
        assert_eq!(super::date(1_798_588_800), "2026-12-30");
        assert_eq!(super::date(-86_400), "1969-12-31");
    }

    #[test]
    fn historique_et_annotation() {
        let Some(dir) = repo() else { return };
        let root = dir.path().canonicalize().unwrap();
        commit(&root, &[("a.txt", "un\ndeux\n"), ("b.txt", "b\n")]);
        commit(&root, &[("b.txt", "b2\n")]);
        commit(&root, &[("a.txt", "un\n2\ntrois\n")]);
        let repository = Repository::discover(&root).unwrap();
        let a = root.join("a.txt");
        let history = repository.file_history(&a, 10).unwrap();
        assert_eq!(
            history.len(),
            2,
            "le commit de b.txt n'est pas dans l'historique de a.txt"
        );
        assert_eq!(history[0].summary, "test");
        assert_eq!(history[0].author, "Test");
        assert_eq!(repository.file_history(&a, 1).unwrap().len(), 1);

        let blame = repository.blame(&a).unwrap();
        assert_eq!(blame.text, "un\n2\ntrois\n");
        assert_eq!(blame.lines.len(), 3);
        assert_eq!(blame.commits.len(), 2);
        assert_eq!(
            blame.lines[1], blame.lines[2],
            "2 et trois : le dernier commit"
        );
        assert_ne!(blame.lines[0], blame.lines[1], "un : le premier");
        assert_eq!(blame.commits[blame.lines[1]].id, history[0].id);
        // Fichier absent du commit : erreur claire.
        fs::write(root.join("nouveau.txt"), "").unwrap();
        assert!(repository.blame(&root.join("nouveau.txt")).is_err());
    }
}
