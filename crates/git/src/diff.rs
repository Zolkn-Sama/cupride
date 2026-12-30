//! Différences ligne par ligne entre deux textes : la version de référence (`base`, le dernier
//! commit ou le fichier sur le disque) et la version courante.
//!
//! - [`hunks`] : blocs de changements, pour les marques de la gouttière et la navigation ;
//! - [`unified`] et [`side_by_side`] : vues des différences, en texte.

use std::ops::Range;
use std::time::Duration;

use similar::{Algorithm, DiffOp, TextDiff};

/// Au-delà, le calcul s'arrête sur une approximation (des blocs plus gros) : la frappe ne doit
/// jamais attendre la gouttière.
const TIMEOUT: Duration = Duration::from_millis(50);

/// Nature d'un bloc de changements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    /// Lignes ajoutées.
    Added,
    /// Lignes modifiées.
    Modified,
    /// Lignes supprimées : le bloc est vide dans la version courante.
    Deleted,
}

/// Bloc de lignes consécutives changées.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    /// Nature du changement.
    pub kind: ChangeKind,
    /// Lignes de la version courante (à partir de 0). Vide pour une suppression : sa position
    /// est la ligne qui suit les lignes supprimées.
    pub lines: Range<usize>,
    /// Lignes correspondantes de la référence.
    pub base: Range<usize>,
}

impl Hunk {
    /// Ligne où placer le curseur pour ce bloc, dans un document de `line_count` lignes.
    pub fn anchor(&self, line_count: usize) -> usize {
        self.lines.start.min(line_count.saturating_sub(1))
    }

    /// Le bloc touche la ligne `line` de la version courante. Une suppression touche la ligne
    /// qui la suit et celle qui la précède.
    pub fn contains(&self, line: usize) -> bool {
        if self.lines.is_empty() {
            line == self.lines.start || line + 1 == self.lines.start
        } else {
            self.lines.contains(&line)
        }
    }
}

fn diff<'a>(base: &'a str, current: &'a str) -> TextDiff<'a, 'a, 'a, str> {
    TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(TIMEOUT)
        .diff_lines(base, current)
}

/// Blocs de changements de `current` par rapport à `base`, dans l'ordre des lignes.
pub fn hunks(base: &str, current: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    for op in diff(base, current).ops() {
        let (kind, old, new) = match *op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (
                ChangeKind::Deleted,
                old_index..old_index + old_len,
                new_index..new_index,
            ),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (
                ChangeKind::Added,
                old_index..old_index,
                new_index..new_index + new_len,
            ),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (
                ChangeKind::Modified,
                old_index..old_index + old_len,
                new_index..new_index + new_len,
            ),
        };
        // Une suppression suivie d'un ajout au même endroit est une modification.
        if let Some(last) = hunks.last_mut()
            && last.base.end == old.start
            && last.lines.end == new.start
        {
            last.kind = ChangeKind::Modified;
            last.base.end = old.end;
            last.lines.end = new.end;
            if last.lines.is_empty() {
                last.kind = ChangeKind::Deleted;
            } else if last.base.is_empty() {
                last.kind = ChangeKind::Added;
            }
            continue;
        }
        hunks.push(Hunk {
            kind,
            lines: new,
            base: old,
        });
    }
    hunks
}

/// Texte des lignes `lines` de `text` (fins de ligne comprises).
pub fn lines_text(text: &str, lines: Range<usize>) -> String {
    text.split_inclusive('\n')
        .skip(lines.start)
        .take(lines.len())
        .collect()
}

/// Vue unifiée : en-têtes `---`/`+++`, blocs `@@`, lignes `-` de `base` et `+` de `current`,
/// trois lignes de contexte. Vide s'il n'y a aucune différence.
pub fn unified(base_name: &str, current_name: &str, base: &str, current: &str) -> String {
    diff(base, current)
        .unified_diff()
        .context_radius(3)
        .header(base_name, current_name)
        .to_string()
}

/// Vue côte à côte : la référence à gauche, la version courante à droite, chaque colonne de
/// `width` caractères (lignes plus longues coupées par `…`). Les lignes identiques loin d'un
/// changement sont résumées. Vide s'il n'y a aucune différence.
pub fn side_by_side(
    base_name: &str,
    current_name: &str,
    base: &str,
    current: &str,
    width: usize,
) -> String {
    let width = width.max(8);
    let diff = diff(base, current);
    let groups = diff.grouped_ops(3);
    if groups.is_empty() {
        return String::new();
    }
    let old: Vec<&str> = diff.old_slices().to_vec();
    let new: Vec<&str> = diff.new_slices().to_vec();
    let number_width = old.len().max(new.len()).max(1).to_string().len();
    let cell = |number: Option<usize>, text: Option<&str>| -> String {
        let number = match number {
            Some(n) => format!("{:>number_width$}", n + 1),
            None => " ".repeat(number_width),
        };
        format!("{number} {}", fit(text.unwrap_or(""), width))
    };
    let mut out = String::new();
    // Pas d'espaces inutiles en fin de ligne.
    let mut push = |line: String| {
        out.push_str(line.trim_end_matches(' '));
        out.push('\n');
    };
    let title = |name: &str| fit(name, width + number_width + 1);
    push(format!(
        "  {} │   {}",
        title(base_name),
        title(current_name)
    ));
    push(format!(
        "{}┼{}",
        "─".repeat(width + number_width + 3),
        "─".repeat(width + number_width + 3)
    ));
    for (i, group) in groups.iter().enumerate() {
        if i > 0 {
            push(format!("{:^w$}", "⋯", w = 2 * (width + number_width) + 7));
        }
        for op in group {
            let (old_range, new_range) = (op.old_range(), op.new_range());
            let (sign_left, sign_right) = match op {
                DiffOp::Equal { .. } => (' ', ' '),
                DiffOp::Delete { .. } => ('-', ' '),
                DiffOp::Insert { .. } => (' ', '+'),
                DiffOp::Replace { .. } => ('-', '+'),
            };
            for row in 0..old_range.len().max(new_range.len()) {
                let left = (row < old_range.len()).then(|| old_range.start + row);
                let right = (row < new_range.len()).then(|| new_range.start + row);
                let mark =
                    |side: Option<usize>, sign: char| if side.is_some() { sign } else { ' ' };
                push(format!(
                    "{} {} │ {} {}",
                    mark(left, sign_left),
                    cell(left, left.map(|l| old[l])),
                    mark(right, sign_right),
                    cell(right, right.map(|r| new[r])),
                ));
            }
        }
    }
    out
}

/// `text` sur une ligne, coupé ou complété pour faire exactement `width` caractères.
fn fit(text: &str, width: usize) -> String {
    let text = text.trim_end_matches(['\n', '\r']).replace('\t', "    ");
    let count = text.chars().count();
    if count > width {
        let mut cut: String = text.chars().take(width - 1).collect();
        cut.push('…');
        cut
    } else {
        format!("{text}{}", " ".repeat(width - count))
    }
}

#[cfg(test)]
mod tests {
    use super::{ChangeKind, Hunk, hunks, lines_text, side_by_side, unified};

    fn kinds(base: &str, current: &str) -> Vec<(ChangeKind, std::ops::Range<usize>)> {
        hunks(base, current)
            .into_iter()
            .map(|h| (h.kind, h.lines))
            .collect()
    }

    #[test]
    fn ajouts_modifications_suppressions() {
        let base = "a\nb\nc\nd\ne\n";
        assert_eq!(kinds(base, base), vec![]);
        assert_eq!(
            kinds(base, "a\nb\nX\nY\nc\nd\ne\n"),
            vec![(ChangeKind::Added, 2..4)]
        );
        assert_eq!(
            kinds(base, "a\nB\nc\nd\ne\n"),
            vec![(ChangeKind::Modified, 1..2)]
        );
        assert_eq!(kinds(base, "a\nd\ne\n"), vec![(ChangeKind::Deleted, 1..1)]);
        assert_eq!(
            kinds(base, "a\nb\nc\nd\ne\nf\n"),
            vec![(ChangeKind::Added, 5..6)]
        );
        // Plusieurs blocs, dans l'ordre.
        assert_eq!(
            kinds(base, "A\nb\nc\ne\nf\n"),
            vec![
                (ChangeKind::Modified, 0..1),
                (ChangeKind::Deleted, 3..3),
                (ChangeKind::Added, 4..5),
            ]
        );
        // Tout nouveau, tout supprimé.
        assert_eq!(kinds("", "x\ny\n"), vec![(ChangeKind::Added, 0..2)]);
        assert_eq!(kinds("x\n", ""), vec![(ChangeKind::Deleted, 0..0)]);
    }

    #[test]
    fn position_des_blocs() {
        let deleted = Hunk {
            kind: ChangeKind::Deleted,
            lines: 3..3,
            base: 3..5,
        };
        assert!(deleted.contains(3) && deleted.contains(2) && !deleted.contains(4));
        assert_eq!(deleted.anchor(10), 3);
        assert_eq!(deleted.anchor(3), 2, "suppression à la fin du document");
        let modified = Hunk {
            kind: ChangeKind::Modified,
            lines: 1..3,
            base: 1..2,
        };
        assert!(modified.contains(2) && !modified.contains(3));
    }

    #[test]
    fn texte_des_lignes() {
        assert_eq!(lines_text("a\nb\nc", 1..3), "b\nc");
        assert_eq!(lines_text("a\nb\n", 2..2), "");
    }

    #[test]
    fn vue_unifiee() {
        assert_eq!(unified("a", "b", "x\n", "x\n"), "");
        let diff = unified("a (HEAD)", "a", "un\ndeux\n", "un\n2\n");
        assert!(diff.starts_with("--- a (HEAD)\n+++ a\n"), "{diff}");
        assert!(diff.contains("-deux\n+2\n"), "{diff}");
    }

    #[test]
    fn vue_cote_a_cote() {
        assert_eq!(side_by_side("a", "b", "x\n", "x\n", 20), "");
        let base: String = (1..=20).map(|i| format!("ligne {i}\n")).collect();
        let current = base
            .replace("ligne 2\n", "ligne deux\n")
            .replace("ligne 15\n", "")
            + "une ligne bien trop longue pour la colonne\n";
        let view = side_by_side("HEAD", "éditeur", &base, &current, 20);
        let lines: Vec<&str> = view.lines().collect();
        assert!(
            lines[0].contains("HEAD") && lines[0].contains("éditeur"),
            "{view}"
        );
        assert!(
            view.contains("-  2 ligne 2              │ +  2 ligne deux"),
            "{view}"
        );
        assert!(view.contains("- 15 ligne 15"), "{view}");
        assert!(view.contains("+ 20 une ligne bien trop…"), "{view}");
        assert!(view.contains('⋯'), "lignes identiques résumées : {view}");
        assert!(!view.contains("ligne 9"), "{view}");
        assert!(lines.iter().all(|l| !l.ends_with(' ')), "{view}");
    }
}
