//! Historique de navigation : les sauts (autre document, ou curseur déplacé loin sans modifier
//! le texte) sont retenus, pour y revenir (`nav back`) puis repartir (`nav forward`).

use std::path::PathBuf;

use cupride_text::{Selections, TextBuffer};

use crate::editor::{DocumentId, Editor};

/// Écart en lignes au-delà duquel un déplacement du curseur est un saut.
pub const JUMP_LINES: usize = 10;

/// Sauts retenus au plus.
const MAX_JUMPS: usize = 100;

/// Un endroit : document (et son fichier, pour le rouvrir s'il a été fermé), position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub document: DocumentId,
    pub path: Option<PathBuf>,
    pub offset: usize,
}

/// Historique des sauts.
#[derive(Debug, Default)]
pub struct Jumps {
    back: Vec<Place>,
    forward: Vec<Place>,
    /// Endroit après la dernière commande, et révision du document à ce moment.
    last: Option<(Place, u64, usize)>,
    /// La commande en cours est un retour ou une avance : pas de saut à retenir.
    navigating: bool,
}

impl Jumps {
    /// Sauts en arrière disponibles.
    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    /// Sauts en avant disponibles.
    pub fn forward_len(&self) -> usize {
        self.forward.len()
    }
}

impl Editor {
    /// Endroit du curseur principal du document actif, sa révision et sa ligne.
    fn current_place(&self) -> Option<(Place, u64, usize)> {
        let id = self.active_id()?;
        let document = self.document(id)?;
        let offset = document.selections().primary().head;
        let line = document.buffer().byte_to_line(offset).ok()?;
        Some((
            Place {
                document: id,
                path: document.path().map(ToOwned::to_owned),
                offset,
            },
            document.revision(),
            line,
        ))
    }

    /// Après chaque commande : un saut depuis l'endroit précédent est retenu.
    pub(crate) fn track_jumps(&mut self) {
        let current = self.current_place();
        let navigating = std::mem::take(&mut self.jumps.navigating);
        if let (Some((before, revision, line)), Some((now, now_revision, now_line))) =
            (&self.jumps.last, &current)
            && !navigating
        {
            let other_document = before.document != now.document;
            let far = before.document == now.document
                && *revision == *now_revision
                && line.abs_diff(*now_line) >= JUMP_LINES;
            if other_document || far {
                if self.jumps.back.len() == MAX_JUMPS {
                    self.jumps.back.remove(0);
                }
                self.jumps.back.push(before.clone());
                self.jumps.forward.clear();
            }
        }
        self.jumps.last = current;
    }

    /// Retient l'endroit actuel avant un saut voulu (définition, symbole…), quelle que soit la
    /// distance.
    pub(crate) fn record_jump(&mut self) {
        if let Some((place, _, _)) = self.current_place() {
            if self.jumps.back.len() == MAX_JUMPS {
                self.jumps.back.remove(0);
            }
            if self.jumps.back.last() != Some(&place) {
                self.jumps.back.push(place);
            }
            self.jumps.forward.clear();
            self.jumps.navigating = true;
        }
    }

    /// Historique de navigation.
    pub fn jumps(&self) -> &Jumps {
        &self.jumps
    }

    /// Va à l'endroit `place` : son document s'il est encore ouvert, sinon son fichier.
    fn go_to_place(&mut self, place: &Place) -> bool {
        let id = if self.document(place.document).is_some() {
            place.document
        } else if let Some(path) = &place.path {
            match self.load(path) {
                Ok(id) => id,
                Err(_) => return false,
            }
        } else {
            return false;
        };
        self.show_document(id);
        if let Some(document) = self.document_mut(id) {
            let offset = place.offset.min(document.buffer().len_bytes());
            document.set_selections(Selections::cursor(offset));
        }
        true
    }

    /// Revient à l'endroit d'avant le dernier saut (`back`), ou repart vers le suivant.
    pub(crate) fn navigate(&mut self, back: bool) -> bool {
        loop {
            let target = if back {
                self.jumps.back.pop()
            } else {
                self.jumps.forward.pop()
            };
            let Some(target) = target else {
                return false;
            };
            let Some((current, _, _)) = self.current_place() else {
                return false;
            };
            if self.go_to_place(&target) {
                if back {
                    self.jumps.forward.push(current);
                } else {
                    self.jumps.back.push(current);
                }
                self.jumps.navigating = true;
                return true;
            }
            // Endroit disparu (fichier supprimé) : le suivant.
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::command::CommandOutput;
    use crate::editor::Editor;

    fn head(editor: &Editor) -> (String, usize) {
        let document = editor.active_document().unwrap();
        (
            document.display_name(),
            cupride_text::TextBuffer::byte_to_line(
                document.buffer(),
                document.selections().primary().head,
            )
            .unwrap()
                + 1,
        )
    }

    #[test]
    fn sauts_retour_et_avance() {
        let dir = tempfile::tempdir().unwrap();
        let long: String = (1..=100).map(|i| format!("ligne {i}\n")).collect();
        std::fs::write(dir.path().join("a.txt"), &long).unwrap();
        std::fs::write(dir.path().join("b.txt"), &long).unwrap();
        let mut e = Editor::new();
        e.open(dir.path().join("a.txt")).unwrap();
        e.flush_events();
        // Sauts déjà retenus (document sans titre de départ éventuel).
        let base = e.jumps().back_len();
        e.execute("edit goto 50").unwrap();
        // Petit déplacement : pas un saut.
        e.execute("edit move down").unwrap();
        e.execute("edit insert x").unwrap();
        e.execute(&format!(
            "file open {} --line 20",
            crate::command::quote(&dir.path().join("b.txt").to_string_lossy())
        ))
        .unwrap();
        assert_eq!(head(&e), ("b.txt".to_owned(), 20));
        assert_eq!(e.jumps().back_len(), base + 2);
        e.execute("nav back").unwrap();
        assert_eq!(head(&e), ("a.txt".to_owned(), 51));
        e.execute("nav back").unwrap();
        assert_eq!(head(&e), ("a.txt".to_owned(), 1));
        for _ in 0..base {
            e.execute("nav back").unwrap();
        }
        assert_eq!(
            e.execute("nav back").unwrap(),
            CommandOutput::message("rien avant dans l'historique de navigation")
        );
        for _ in 0..base {
            e.execute("nav forward").unwrap();
        }
        e.execute("nav forward").unwrap();
        e.execute("nav forward").unwrap();
        assert_eq!(head(&e), ("b.txt".to_owned(), 20));
        // Un nouveau saut efface les sauts en avant.
        e.execute("nav back").unwrap();
        e.execute("edit goto 90").unwrap();
        assert_eq!(e.jumps().forward_len(), 0);
        // Document fermé : rouvert depuis son fichier.
        e.execute("nav back").unwrap();
        assert_eq!(head(&e), ("a.txt".to_owned(), 51));
        e.execute("nav forward").unwrap();
        e.execute("file close --force").unwrap();
        e.execute("nav back").unwrap();
        assert_eq!(head(&e).0, "a.txt");
    }
}
