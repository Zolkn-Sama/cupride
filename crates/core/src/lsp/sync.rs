//! Positions LSP (ligne, colonne en UTF-8 ou UTF-16) et modifications incrémentales des
//! documents.

use cupride_text::{Edit, Rope, TextBuffer};
use serde_json::{Value, json};

use super::PositionEncoding;

/// Au-delà, une transaction est envoyée en texte complet.
pub const MAX_INCREMENTAL_CHANGES: usize = 512;

/// Une position : ligne, colonne en octets UTF-8 et en unités UTF-16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub utf8: usize,
    pub utf16: usize,
}

impl Position {
    /// Position LSP (`{line, character}`) dans l'encodage `encoding`.
    pub fn to_json(self, encoding: PositionEncoding) -> Value {
        let character = match encoding {
            PositionEncoding::Utf8 => self.utf8,
            PositionEncoding::Utf16 => self.utf16,
        };
        json!({ "line": self.line, "character": character })
    }

    /// Position après le texte `inserted`, inséré ici.
    fn advance(self, inserted: &str) -> Self {
        match inserted.rfind('\n') {
            Some(last) => {
                let tail = &inserted[last + 1..];
                Self {
                    line: self.line + inserted.matches('\n').count(),
                    utf8: tail.len(),
                    utf16: tail.encode_utf16().count(),
                }
            }
            None => Self {
                line: self.line,
                utf8: self.utf8 + inserted.len(),
                utf16: self.utf16 + inserted.encode_utf16().count(),
            },
        }
    }
}

/// Position de l'octet `offset` du texte.
pub fn position_at(text: &Rope, offset: usize) -> Option<Position> {
    let line = text.byte_to_line(offset).ok()?;
    let start = text.line_to_byte(line).ok()?;
    let before = text.slice(start..offset).ok()?;
    Some(Position {
        line,
        utf8: before.len(),
        utf16: before.encode_utf16().count(),
    })
}

/// Octet de la position LSP `position` (`{line, character}` dans l'encodage `encoding`). Une
/// colonne au-delà de la ligne est ramenée à sa fin, une ligne au-delà du texte à la fin du
/// texte, une colonne au milieu d'un caractère à son début.
pub fn offset_of(text: &Rope, position: &Value, encoding: PositionEncoding) -> Option<usize> {
    let line = usize::try_from(position["line"].as_u64()?).ok()?;
    let character = usize::try_from(position["character"].as_u64()?).ok()?;
    if line >= text.len_lines() {
        return Some(text.len_bytes());
    }
    let start = text.line_to_byte(line).ok()?;
    let content = text.line(line).ok()?;
    let mut units = 0;
    for (index, c) in content.char_indices() {
        if units >= character {
            return Some(start + index);
        }
        units += match encoding {
            PositionEncoding::Utf8 => c.len_utf8(),
            PositionEncoding::Utf16 => c.len_utf16(),
        };
        if units > character {
            return Some(start + index);
        }
    }
    Some(start + content.len())
}

/// Plage en octets d'une plage LSP (`{start, end}`).
pub fn range_of(
    text: &Rope,
    range: &Value,
    encoding: PositionEncoding,
) -> Option<std::ops::Range<usize>> {
    let start = offset_of(text, &range["start"], encoding)?;
    let end = offset_of(text, &range["end"], encoding)?;
    Some(start.min(end)..end.max(start))
}

/// Plage LSP de la plage en octets `range`.
pub fn lsp_range(
    text: &Rope,
    range: std::ops::Range<usize>,
    encoding: PositionEncoding,
) -> Option<Value> {
    Some(json!({
        "start": position_at(text, range.start)?.to_json(encoding),
        "end": position_at(text, range.end)?.to_json(encoding),
    }))
}

/// Une modification pour le serveur : plage remplacée (dans le texte d'avant elle) et texte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChange {
    pub start: Position,
    pub end: Position,
    pub text: String,
}

impl TextChange {
    /// Changement LSP (`TextDocumentContentChangeEvent`).
    pub fn to_json(&self, encoding: PositionEncoding) -> Value {
        json!({
            "range": { "start": self.start.to_json(encoding), "end": self.end.to_json(encoding) },
            "text": self.text,
        })
    }
}

/// Modifications `applied`, appliquées dans l'ordre pour arriver au texte `text`, traduites
/// pour le serveur : chaque plage dans le texte tel qu'il était juste avant elle. Comme pour
/// Tree-sitter, une transaction de plusieurs modifications est rejouée depuis le texte d'avant ;
/// `text` est identique à la fin. `None` : trop de modifications, à envoyer en texte complet.
pub fn text_changes(text: &mut Rope, applied: &[Edit]) -> Option<Vec<TextChange>> {
    if applied.len() > MAX_INCREMENTAL_CHANGES {
        return None;
    }
    let change = |text: &Rope, edit: &Edit| -> Option<TextChange> {
        let start = position_at(text, edit.start)?;
        Some(TextChange {
            start,
            end: start.advance(&edit.removed),
            text: edit.inserted.clone(),
        })
    };
    // Une seule modification : le texte avant son début n'a pas changé.
    if let [edit] = applied {
        return change(text, edit).map(|c| vec![c]);
    }
    let mut undone = 0;
    for edit in applied.iter().rev() {
        if edit.inverse().apply(text).is_err() {
            break;
        }
        undone += 1;
    }
    let mut changes = Vec::with_capacity(applied.len());
    let mut valid = undone == applied.len();
    for edit in &applied[applied.len() - undone..] {
        if valid {
            match change(text, edit) {
                Some(c) => changes.push(c),
                None => valid = false,
            }
        }
        if edit.apply(text).is_err() {
            tracing::error!("modification impossible à rejouer : changements LSP");
            return None;
        }
    }
    valid.then_some(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTF8: PositionEncoding = PositionEncoding::Utf8;
    const UTF16: PositionEncoding = PositionEncoding::Utf16;

    #[test]
    fn positions_avec_emojis_et_hors_plan_de_base() {
        // « 😀 » : 4 octets, 2 unités UTF-16 ; « 𝄞 » (hors du plan de base) aussi ; « é » : 2 et 1.
        let text = Rope::from_text("é😀x\n𝄞a\n");
        let x = "é😀".len();
        let at = position_at(&text, x).unwrap();
        assert_eq!(
            at,
            Position {
                line: 0,
                utf8: 6,
                utf16: 3
            }
        );
        assert_eq!(at.to_json(UTF16), json!({"line": 0, "character": 3}));
        assert_eq!(at.to_json(UTF8), json!({"line": 0, "character": 6}));
        assert_eq!(
            offset_of(&text, &json!({"line": 0, "character": 3}), UTF16),
            Some(x)
        );
        assert_eq!(
            offset_of(&text, &json!({"line": 0, "character": 6}), UTF8),
            Some(x)
        );
        let a = text.line_to_byte(1).unwrap() + "𝄞".len();
        assert_eq!(
            position_at(&text, a).unwrap(),
            Position {
                line: 1,
                utf8: 4,
                utf16: 2
            }
        );
        assert_eq!(
            offset_of(&text, &json!({"line": 1, "character": 2}), UTF16),
            Some(a)
        );
        // Au milieu d'une paire de substitution : début du caractère.
        assert_eq!(
            offset_of(&text, &json!({"line": 1, "character": 1}), UTF16),
            Some(text.line_to_byte(1).unwrap())
        );
        // Au-delà de la ligne, au-delà du texte.
        assert_eq!(
            offset_of(&text, &json!({"line": 0, "character": 99}), UTF16),
            Some("é😀x".len())
        );
        assert_eq!(
            offset_of(&text, &json!({"line": 9, "character": 0}), UTF16),
            Some(text.len_bytes())
        );
        let range = lsp_range(&text, 0..x, UTF16).unwrap();
        assert_eq!(range_of(&text, &range, UTF16), Some(0..x));
    }

    #[test]
    fn modification_seule() {
        let mut text = Rope::from_text("a😀b\nsuite");
        let start = "a😀".len();
        let edit = Edit::replace(&text, start..start + 1, "\n🎉").unwrap();
        edit.apply(&mut text).unwrap();
        let changes = text_changes(&mut text, &[edit]).unwrap();
        assert_eq!(
            changes[0].to_json(UTF16),
            json!({
                "range": {
                    "start": {"line": 0, "character": 3},
                    "end": {"line": 0, "character": 4},
                },
                "text": "\n🎉",
            })
        );
        assert_eq!(changes[0].end.utf8, 6);
    }

    #[test]
    fn transaction_rejouee() {
        let mut text = Rope::from_text("un\ndeux\n");
        let first = Edit::insert(0, "😀\n");
        first.apply(&mut text).unwrap();
        // Seconde modification exprimée après la première : « deux » est en ligne 2.
        let at = text.line_to_byte(2).unwrap();
        let second = Edit::replace(&text, at..at + 4, "trois").unwrap();
        second.apply(&mut text).unwrap();
        let final_text = text.to_string();
        let changes = text_changes(&mut text, &[first, second]).unwrap();
        assert_eq!(text.to_string(), final_text);
        assert_eq!(
            changes[0].start,
            Position {
                line: 0,
                utf8: 0,
                utf16: 0
            }
        );
        assert_eq!(changes[1].start.line, 2);
        assert_eq!(
            changes[1].end,
            Position {
                line: 2,
                utf8: 4,
                utf16: 4
            }
        );
        // Appliquées dans l'ordre au texte d'origine, elles donnent le texte final.
        let mut replay = Rope::from_text("un\ndeux\n");
        for change in &changes {
            let range = range_of(
                &replay,
                &json!({"start": change.start.to_json(UTF16), "end": change.end.to_json(UTF16)}),
                UTF16,
            )
            .unwrap();
            Edit::replace(&replay, range, &change.text)
                .unwrap()
                .apply(&mut replay)
                .unwrap();
        }
        assert_eq!(replay.to_string(), final_text);
    }
}
