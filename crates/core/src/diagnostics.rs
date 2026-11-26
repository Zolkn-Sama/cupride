//! Diagnostics des serveurs de langage (erreurs, avertissements…), par fichier, et listes
//! d'emplacements affichées dans les panneaux (diagnostics du projet, références…).

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use cupride_text::{Rope, TextBuffer};
use serde_json::Value;

use crate::lsp::PositionEncoding;
use crate::lsp::sync::range_of;

/// Gravité d'un diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
}

impl Severity {
    /// Gravité LSP (1 à 4 ; absente : erreur).
    fn from_lsp(value: Option<u64>) -> Self {
        match value {
            Some(2) => Self::Warning,
            Some(3) => Self::Information,
            Some(4) => Self::Hint,
            _ => Self::Error,
        }
    }

    /// Nom en clair.
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "erreur",
            Self::Warning => "avertissement",
            Self::Information => "information",
            Self::Hint => "suggestion",
        }
    }

    /// Symbole court.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Error => "✖",
            Self::Warning => "⚠",
            Self::Information => "ℹ",
            Self::Hint => "·",
        }
    }
}

/// Un diagnostic d'un serveur.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    /// Origine : `rustc`, `clang`…
    pub source: Option<String>,
    pub code: Option<String>,
    /// Plage LSP, dans l'encodage du serveur.
    pub range: Value,
    pub encoding: PositionEncoding,
    /// Ligne de début (à partir de 0).
    pub line: usize,
    /// Diagnostic tel que reçu, pour le renvoyer au serveur (actions de code).
    pub raw: Value,
}

impl Diagnostic {
    /// Diagnostic LSP `value`, venu d'un serveur qui compte en `encoding`.
    pub fn from_lsp(value: &Value, encoding: PositionEncoding) -> Option<Self> {
        let message = value["message"].as_str()?.to_owned();
        let code = match &value["code"] {
            Value::String(code) => Some(code.clone()),
            Value::Number(code) => Some(code.to_string()),
            _ => None,
        };
        Some(Self {
            severity: Severity::from_lsp(value["severity"].as_u64()),
            message,
            source: value["source"].as_str().map(ToOwned::to_owned),
            code,
            range: value["range"].clone(),
            encoding,
            line: usize::try_from(value["range"]["start"]["line"].as_u64()?).ok()?,
            raw: value.clone(),
        })
    }

    /// Plage du diagnostic dans le texte `text`.
    pub fn byte_range(&self, text: &Rope) -> Option<Range<usize>> {
        range_of(text, &self.range, self.encoding)
    }

    /// Texte affiché : « erreur : message (source code) ».
    pub fn label(&self) -> String {
        let message = self.message.lines().next().unwrap_or_default();
        let origin = match (&self.source, &self.code) {
            (Some(source), Some(code)) => format!(" ({source} {code})"),
            (Some(source), None) => format!(" ({source})"),
            (None, Some(code)) => format!(" ({code})"),
            (None, None) => String::new(),
        };
        format!("{} : {message}{origin}", self.severity.name())
    }
}

/// Diagnostics de tous les fichiers.
#[derive(Debug, Default)]
pub struct Diagnostics {
    by_path: BTreeMap<PathBuf, Vec<Diagnostic>>,
    generation: u64,
}

impl Diagnostics {
    /// Remplace les diagnostics du fichier `path` (liste vide : plus aucun).
    pub(crate) fn set(&mut self, path: PathBuf, mut diagnostics: Vec<Diagnostic>) {
        diagnostics.sort_by(|a, b| a.line.cmp(&b.line).then(a.severity.cmp(&b.severity)));
        if diagnostics.is_empty() {
            if self.by_path.remove(&path).is_none() {
                return;
            }
        } else {
            self.by_path.insert(path, diagnostics);
        }
        self.generation += 1;
    }

    /// Diagnostics du fichier `path`, triés par ligne.
    pub fn for_path(&self, path: &Path) -> &[Diagnostic] {
        self.by_path.get(path).map_or(&[], Vec::as_slice)
    }

    /// Fichiers et leurs diagnostics.
    pub fn iter(&self) -> impl Iterator<Item = (&Path, &[Diagnostic])> {
        self.by_path
            .iter()
            .map(|(p, d)| (p.as_path(), d.as_slice()))
    }

    /// Numéro qui change à chaque changement.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Nombre de diagnostics par gravité : (erreurs, avertissements, autres).
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for diagnostic in self.by_path.values().flatten() {
            match diagnostic.severity {
                Severity::Error => counts.0 += 1,
                Severity::Warning => counts.1 += 1,
                _ => counts.2 += 1,
            }
        }
        counts
    }
}

/// Un emplacement d'une liste : ligne et colonne (à partir de 1, colonne en caractères), texte,
/// gravité éventuelle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub line: usize,
    pub column: usize,
    pub text: String,
    pub severity: Option<Severity>,
}

/// Emplacements d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationFile {
    pub path: PathBuf,
    pub items: Vec<Location>,
}

/// Liste d'emplacements montrée dans un panneau.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocationList {
    /// Bilan affiché en tête.
    pub title: String,
    pub files: Vec<LocationFile>,
    /// Change quand la liste change.
    pub generation: u64,
}

/// Colonne (en caractères, à partir de 1) de l'octet `offset` du texte.
pub(crate) fn char_column(text: &Rope, offset: usize) -> usize {
    let line = text.byte_to_line(offset).unwrap_or_default();
    let start = text.line_to_byte(line).unwrap_or_default();
    text.slice(start..offset).map_or(0, |s| s.chars().count()) + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn diagnostic_lsp() {
        let value = json!({
            "range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 3}},
            "severity": 2,
            "code": 42,
            "source": "clang",
            "message": "variable inutilisée\nnote : déclarée ici",
        });
        let diagnostic = Diagnostic::from_lsp(&value, PositionEncoding::Utf16).unwrap();
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(
            diagnostic.label(),
            "avertissement : variable inutilisée (clang 42)"
        );
        let text = Rope::from_text("é😀x\n");
        // Colonnes UTF-16 1 à 3 : l'emoji.
        assert_eq!(diagnostic.byte_range(&text), Some(2..6));
        assert_eq!(char_column(&text, 6), 3);
    }

    #[test]
    fn par_fichier() {
        let mut all = Diagnostics::default();
        let d = |line: u64, severity: u64| {
            Diagnostic::from_lsp(
                &json!({"range": {"start": {"line": line, "character": 0}, "end": {"line": line, "character": 1}}, "severity": severity, "message": "m"}),
                PositionEncoding::Utf8,
            )
            .unwrap()
        };
        all.set(PathBuf::from("/a.c"), vec![d(5, 1), d(1, 2), d(1, 1)]);
        let lines: Vec<_> = all
            .for_path(Path::new("/a.c"))
            .iter()
            .map(|d| (d.line, d.severity))
            .collect();
        assert_eq!(
            lines,
            [
                (1, Severity::Error),
                (1, Severity::Warning),
                (5, Severity::Error)
            ]
        );
        assert_eq!(all.counts(), (2, 1, 0));
        let generation = all.generation();
        all.set(PathBuf::from("/b.c"), Vec::new());
        assert_eq!(all.generation(), generation, "rien à retirer");
        all.set(PathBuf::from("/a.c"), Vec::new());
        assert_eq!(all.iter().count(), 0);
    }
}
