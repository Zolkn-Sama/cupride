//! Modifications de plusieurs fichiers proposées par un serveur (`WorkspaceEdit`) : renommage,
//! actions de code, `workspace/applyEdit`.

use std::path::PathBuf;

use cupride_text::{Edit, EditKind, TextBuffer};
use serde_json::Value;

use super::PositionEncoding;
use super::sync::range_of;
use crate::command::CommandError;
use crate::diagnostics::{Location, LocationFile, LocationList};
use crate::editor::Editor;

/// Modifications d'un fichier : plages LSP et texte de remplacement.
#[derive(Debug, Clone, PartialEq)]
pub struct FileEdits {
    pub path: PathBuf,
    pub edits: Vec<(Value, String)>,
}

/// Modifications d'un `WorkspaceEdit`, dans l'encodage du serveur qui les propose.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorkspaceChange {
    pub files: Vec<FileEdits>,
    /// Fichiers à créer.
    pub creates: Vec<PathBuf>,
    /// Fichiers à renommer : (ancien, nouveau).
    pub renames: Vec<(PathBuf, PathBuf)>,
    pub encoding: PositionEncoding,
}

impl WorkspaceChange {
    /// `WorkspaceEdit` LSP (`changes` ou `documentChanges`).
    pub fn from_lsp(value: &Value, encoding: PositionEncoding) -> Self {
        let mut change = Self {
            encoding,
            ..Self::default()
        };
        let text_edits = |edits: &Value| -> Vec<(Value, String)> {
            edits
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| Some((e["range"].clone(), e["newText"].as_str()?.to_owned())))
                .collect()
        };
        let mut add = |path: PathBuf, edits: Vec<(Value, String)>| {
            if edits.is_empty() {
                return;
            }
            match change.files.iter_mut().find(|f| f.path == path) {
                Some(file) => file.edits.extend(edits),
                None => change.files.push(FileEdits { path, edits }),
            }
        };
        if let Some(changes) = value["documentChanges"].as_array() {
            for item in changes {
                match item["kind"].as_str() {
                    Some("create") => {
                        if let Some(path) = item["uri"].as_str().and_then(super::uri::uri_to_path) {
                            change.creates.push(path);
                        }
                    }
                    Some("rename") => {
                        let from = item["oldUri"].as_str().and_then(super::uri::uri_to_path);
                        let to = item["newUri"].as_str().and_then(super::uri::uri_to_path);
                        if let (Some(from), Some(to)) = (from, to) {
                            change.renames.push((from, to));
                        }
                    }
                    Some(_) => {}
                    None => {
                        if let Some(path) = item["textDocument"]["uri"]
                            .as_str()
                            .and_then(super::uri::uri_to_path)
                        {
                            add(path, text_edits(&item["edits"]));
                        }
                    }
                }
            }
        } else if let Some(changes) = value["changes"].as_object() {
            for (uri, edits) in changes {
                if let Some(path) = super::uri::uri_to_path(uri) {
                    add(path, text_edits(edits));
                }
            }
        }
        change
    }

    /// Nombre de modifications de texte.
    pub fn count(&self) -> usize {
        self.files.iter().map(|f| f.edits.len()).sum()
    }

    /// Rien à faire.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.creates.is_empty() && self.renames.is_empty()
    }
}

impl Editor {
    /// Texte d'un fichier : son document s'il est ouvert, sinon le disque.
    fn file_text(&self, path: &std::path::Path) -> cupride_text::Rope {
        match self.find_by_path(path).and_then(|id| self.document(id)) {
            Some(document) => document.buffer().clone(),
            None => {
                cupride_text::Rope::from_text(&std::fs::read_to_string(path).unwrap_or_default())
            }
        }
    }

    /// Aperçu de `change` : chaque ligne modifiée telle qu'elle deviendra, par fichier.
    pub(crate) fn preview_change(&self, title: String, change: &WorkspaceChange) -> LocationList {
        let mut files = Vec::new();
        for file in &change.files {
            let text = self.file_text(&file.path);
            let mut ranges: Vec<(std::ops::Range<usize>, &str)> = file
                .edits
                .iter()
                .filter_map(|(range, new)| {
                    Some((range_of(&text, range, change.encoding)?, new.as_str()))
                })
                .collect();
            ranges.sort_by_key(|(r, _)| r.start);
            let mut items: Vec<Location> = Vec::new();
            let mut lines: Vec<usize> = ranges
                .iter()
                .filter_map(|(r, _)| text.byte_to_line(r.start).ok())
                .collect();
            lines.dedup();
            for line in lines {
                let Ok(span) = text.line_content_range(line) else {
                    continue;
                };
                // La ligne avec ses modifications.
                let mut new_line = String::new();
                let mut at = span.start;
                let mut column = None;
                for (range, new) in ranges
                    .iter()
                    .filter(|(r, _)| r.start >= span.start && r.start <= span.end)
                {
                    column.get_or_insert(crate::diagnostics::char_column(&text, range.start));
                    new_line.push_str(&text.slice(at..range.start.max(at)).unwrap_or_default());
                    new_line.push_str(new);
                    at = range.end.max(at);
                }
                new_line.push_str(&text.slice(at.min(span.end)..span.end).unwrap_or_default());
                items.push(Location {
                    line: line + 1,
                    column: column.unwrap_or(1),
                    text: new_line.trim().to_owned(),
                    severity: None,
                });
            }
            files.push(LocationFile {
                path: file.path.clone(),
                items,
            });
        }
        LocationList {
            title,
            files,
            generation: self.locations_generation,
        }
    }

    /// Applique `change` : un fichier ouvert est modifié dans son document (une modification
    /// annulable, à enregistrer) ; un autre est réécrit sur le disque. Renvoie le nombre de
    /// modifications et de fichiers.
    pub(crate) fn apply_change(
        &mut self,
        change: &WorkspaceChange,
    ) -> Result<(usize, usize), CommandError> {
        for path in &change.creates {
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| CommandError::Failed(e.to_string()))?;
                }
                std::fs::write(path, "").map_err(|e| CommandError::Failed(e.to_string()))?;
            }
        }
        let (mut count, mut files) = (0, 0);
        for file in &change.files {
            let already_open = self.find_by_path(&file.path);
            let id = match already_open {
                Some(id) => id,
                None => self.load(&file.path)?,
            };
            let Some(document) = self.document_mut(id) else {
                continue;
            };
            let mut edits: Vec<(std::ops::Range<usize>, &str)> = file
                .edits
                .iter()
                .filter_map(|(range, new)| {
                    Some((
                        range_of(document.buffer(), range, change.encoding)?,
                        new.as_str(),
                    ))
                })
                .collect();
            // De la fin vers le début : les positions des suivantes ne bougent pas.
            edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
            document.transact(EditKind::Other, |buffer, tx| {
                for (range, new) in &edits {
                    let edit = Edit::replace(buffer, range.clone(), *new)?;
                    tx.apply(buffer, edit)?;
                }
                Ok(())
            })?;
            count += edits.len();
            files += 1;
            if already_open.is_none() {
                document.save()?;
                self.close(id);
            }
        }
        for (from, to) in &change.renames {
            std::fs::rename(from, to)
                .map_err(|e| CommandError::Failed(format!("{}: {e}", from.display())))?;
            if let Some(id) = self.find_by_path(from)
                && let Some(document) = self.document_mut(id)
            {
                document.set_path(to.clone());
            }
        }
        self.flush_events();
        Ok((count, files))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::lsp::uri::path_to_uri;

    #[test]
    fn modifications_ouvertes_et_fermees() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("a.c"), "int ancien = 1;\nint b = ancien;\n").unwrap();
        std::fs::write(root.join("b.c"), "extern int ancien;\n").unwrap();
        let mut editor = Editor::new();
        editor.open(root.join("a.c")).unwrap();
        let edit = |line: u64, start: u64| json!({"range": {"start": {"line": line, "character": start}, "end": {"line": line, "character": start + 6}}, "newText": "nouveau"});
        let change = WorkspaceChange::from_lsp(
            &json!({"documentChanges": [
                {"textDocument": {"uri": path_to_uri(&root.join("a.c")), "version": 0}, "edits": [edit(0, 4), edit(1, 8)]},
                {"textDocument": {"uri": path_to_uri(&root.join("b.c")), "version": null}, "edits": [edit(0, 11)]},
                {"kind": "create", "uri": path_to_uri(&root.join("neuf.c"))},
            ]}),
            PositionEncoding::Utf16,
        );
        assert_eq!(change.count(), 3);
        let preview = editor.preview_change("aperçu".to_owned(), &change);
        assert_eq!(preview.files[0].items[1].text, "int b = nouveau;");
        assert_eq!(
            (
                preview.files[0].items[1].line,
                preview.files[0].items[1].column
            ),
            (2, 9)
        );
        assert_eq!(editor.apply_change(&change).unwrap(), (3, 2));
        // Fichier ouvert : modifié dans son document, pas sur le disque.
        let a = editor.active_document().unwrap();
        assert_eq!(
            a.buffer().to_string(),
            "int nouveau = 1;\nint b = nouveau;\n"
        );
        assert!(a.is_modified());
        // Fichier fermé : réécrit, et pas laissé ouvert.
        assert_eq!(
            std::fs::read_to_string(root.join("b.c")).unwrap(),
            "extern int nouveau;\n"
        );
        assert!(editor.find_by_path(&root.join("b.c")).is_none());
        assert!(root.join("neuf.c").exists());
        // Une seule modification à annuler.
        editor.execute("edit undo").unwrap();
        assert_eq!(
            editor.active_document().unwrap().buffer().to_string(),
            "int ancien = 1;\nint b = ancien;\n"
        );
        // Forme `changes`.
        let simple = WorkspaceChange::from_lsp(
            &json!({"changes": {path_to_uri(&root.join("a.c")): [edit(0, 4)]}}),
            PositionEncoding::Utf8,
        );
        assert_eq!(simple.files.len(), 1);
    }
}
