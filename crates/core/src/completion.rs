//! Complétion : propositions d'un serveur de langage, filtrées localement pendant la frappe.
//!
//! La requête part sans attendre ; quand la réponse arrive, les propositions sont filtrées
//! (recherche floue) avec ce qui a été tapé depuis le début du mot. Tant que la fenêtre est
//! ouverte, chaque frappe refiltre sur place, sans redemander au serveur (sauf liste incomplète).

use std::ops::Range;

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde_json::Value;

use crate::editor::DocumentId;
use crate::lsp::{PositionEncoding, ServerKey};

/// Propositions au plus gardées après filtrage.
pub const MAX_SHOWN: usize = 200;

/// Genre d'une proposition, en clair (`CompletionItemKind`).
fn kind_name(kind: Option<u64>) -> Option<&'static str> {
    Some(match kind? {
        1 => "texte",
        2 => "méthode",
        3 => "fonction",
        4 => "constructeur",
        5 => "champ",
        6 => "variable",
        7 => "classe",
        8 => "interface",
        9 => "module",
        10 => "propriété",
        11 => "unité",
        12 => "valeur",
        13 => "énumération",
        14 => "mot-clé",
        15 => "snippet",
        16 => "couleur",
        17 => "fichier",
        18 => "référence",
        19 => "dossier",
        20 => "variante",
        21 => "constante",
        22 => "structure",
        23 => "événement",
        24 => "opérateur",
        25 => "paramètre de type",
        _ => return None,
    })
}

/// Texte d'une documentation LSP (texte brut ou `MarkupContent`).
pub(crate) fn documentation_text(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Object(_) => value["value"].as_str()?.to_owned(),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Une proposition.
#[derive(Debug, Clone, PartialEq)]
pub struct CompletionItem {
    pub label: String,
    /// Précision après le libellé (`labelDetails`).
    pub label_detail: Option<String>,
    pub kind: Option<&'static str>,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub(crate) filter_text: String,
    pub(crate) sort_text: String,
    /// Texte inséré, et s'il s'agit d'un snippet.
    pub(crate) insert_text: String,
    pub(crate) snippet: bool,
    /// Plage remplacée (LSP), si le serveur la donne.
    pub(crate) range: Option<Value>,
    /// Autres modifications (imports ajoutés…), LSP.
    pub(crate) additional_edits: Vec<Value>,
    pub(crate) preselect: bool,
    /// Proposition brute, pour `completionItem/resolve`.
    pub(crate) raw: Value,
    pub(crate) resolved: bool,
}

impl CompletionItem {
    /// Proposition LSP `value`.
    pub(crate) fn from_lsp(value: &Value) -> Option<Self> {
        // clangd fait précéder ses libellés d'une espace (ou d'une puce).
        let label = value["label"]
            .as_str()?
            .trim()
            .trim_start_matches('•')
            .trim()
            .to_owned();
        let edit = &value["textEdit"];
        let (range, new_text) = if edit.is_object() {
            // `InsertReplaceEdit` : la plage d'insertion.
            let range = if edit["insert"].is_object() {
                edit["insert"].clone()
            } else {
                edit["range"].clone()
            };
            (Some(range), edit["newText"].as_str().map(ToOwned::to_owned))
        } else {
            (None, None)
        };
        let insert_text = new_text
            .or_else(|| value["insertText"].as_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| label.clone());
        Some(Self {
            label_detail: value["labelDetails"]["detail"]
                .as_str()
                .or(value["labelDetails"]["description"].as_str())
                .map(ToOwned::to_owned),
            kind: kind_name(value["kind"].as_u64()),
            detail: value["detail"].as_str().map(ToOwned::to_owned),
            documentation: documentation_text(&value["documentation"]),
            filter_text: value["filterText"]
                .as_str()
                .map_or_else(|| label.clone(), ToOwned::to_owned),
            sort_text: value["sortText"]
                .as_str()
                .map_or_else(|| label.clone(), ToOwned::to_owned),
            insert_text,
            snippet: value["insertTextFormat"].as_u64() == Some(2),
            range,
            additional_edits: value["additionalTextEdits"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            preselect: value["preselect"].as_bool().unwrap_or(false),
            raw: value.clone(),
            resolved: false,
            label,
        })
    }

    /// Complète la proposition avec la réponse à `completionItem/resolve`.
    pub(crate) fn resolve(&mut self, value: &Value) {
        if let Some(documentation) = documentation_text(&value["documentation"]) {
            self.documentation = Some(documentation);
        }
        if let Some(detail) = value["detail"].as_str() {
            self.detail = Some(detail.to_owned());
        }
        if let Some(edits) = value["additionalTextEdits"].as_array() {
            self.additional_edits = edits.clone();
        }
        self.resolved = true;
    }
}

/// Propositions de complétion ouvertes dans un document.
#[derive(Debug, Clone)]
pub struct Completion {
    pub(crate) document: DocumentId,
    pub(crate) server: ServerKey,
    pub(crate) encoding: PositionEncoding,
    /// Début du mot complété, en octets.
    pub(crate) start: usize,
    pub(crate) items: Vec<CompletionItem>,
    /// Rangs des propositions qui correspondent au texte tapé, de la meilleure à la moins bonne.
    pub(crate) filtered: Vec<usize>,
    pub(crate) selected: usize,
    /// Texte tapé depuis le début du mot, au dernier filtrage.
    pub(crate) filter: String,
    /// La liste est incomplète : le serveur est redemandé à chaque frappe.
    pub(crate) incomplete: bool,
}

impl Completion {
    /// Propositions construites hors d'un serveur (propositions LSP `items`, mot commencé à
    /// `start`, filtrées avec `filter`) : pour les tests de l'affichage.
    pub fn from_lsp_items(
        document: DocumentId,
        start: usize,
        items: &[Value],
        filter: &str,
    ) -> Self {
        let mut completion = Self {
            document,
            server: ServerKey {
                language: String::new(),
                root: std::path::PathBuf::new(),
            },
            encoding: PositionEncoding::default(),
            start,
            items: items.iter().filter_map(CompletionItem::from_lsp).collect(),
            filtered: Vec::new(),
            selected: 0,
            filter: String::new(),
            incomplete: false,
        };
        completion.refilter(filter);
        completion
    }

    /// Propositions affichées, dans l'ordre.
    pub fn shown(&self) -> impl Iterator<Item = &CompletionItem> {
        self.filtered.iter().map(|&i| &self.items[i])
    }

    /// Rang de la proposition choisie parmi celles affichées.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Proposition choisie.
    pub fn selected_item(&self) -> Option<&CompletionItem> {
        self.filtered.get(self.selected).map(|&i| &self.items[i])
    }

    /// Début du mot complété, en octets.
    pub fn start(&self) -> usize {
        self.start
    }

    /// Texte tapé depuis le début du mot.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Filtre les propositions avec `filter` (recherche floue) ; à score égal, l'ordre du
    /// serveur (`sortText`). Sans texte tapé : toutes, dans l'ordre du serveur.
    pub(crate) fn refilter(&mut self, filter: &str) {
        self.filter = filter.to_owned();
        let mut matcher = Matcher::new(Config::DEFAULT);
        let pattern = Pattern::parse(filter, CaseMatching::Smart, Normalization::Smart);
        let mut buffer = Vec::new();
        let mut scored: Vec<(u32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                if filter.is_empty() {
                    return Some((0, index));
                }
                let haystack = Utf32Str::new(&item.filter_text, &mut buffer);
                Some((pattern.score(haystack, &mut matcher)?, index))
            })
            .collect();
        // À score égal : ce qui commence exactement par le texte tapé (casse comprise), puis
        // l'ordre du serveur.
        let exact = |index: usize| self.items[index].filter_text.starts_with(filter);
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| exact(b.1).cmp(&exact(a.1)))
                .then_with(|| self.items[a.1].sort_text.cmp(&self.items[b.1].sort_text))
        });
        scored.truncate(MAX_SHOWN);
        self.filtered = scored.into_iter().map(|(_, i)| i).collect();
        self.selected = self
            .filtered
            .iter()
            .position(|&i| self.items[i].preselect)
            .unwrap_or(0);
    }

    /// Choisit la proposition `delta` rangs plus loin (en tournant).
    pub(crate) fn move_selection(&mut self, delta: isize) {
        let count = self.filtered.len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        }
    }

    /// Rang de la proposition choisie dans la liste du serveur.
    pub(crate) fn selected_index(&self) -> Option<usize> {
        self.filtered.get(self.selected).copied()
    }
}

/// Caractère d'un identifiant (le mot complété).
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Début du mot qui finit à `head` dans `line_before` (le texte de la ligne avant le curseur) :
/// position en octets dans ce texte.
pub(crate) fn word_start(line_before: &str) -> usize {
    line_before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word_char(*c))
        .last()
        .map_or(line_before.len(), |(i, _)| i)
}

/// Plage remplacée par une proposition : celle du serveur, prolongée jusqu'au curseur (ce qui a
/// été tapé depuis la requête), sinon du début du mot au curseur.
pub(crate) fn replaced_range(
    text: &cupride_text::Rope,
    item: &CompletionItem,
    start: usize,
    head: usize,
    encoding: PositionEncoding,
) -> Range<usize> {
    match item
        .range
        .as_ref()
        .and_then(|r| crate::lsp::sync::range_of(text, r, encoding))
    {
        Some(range) => range.start.min(head)..range.end.max(head),
        None => start.min(head)..head,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn completion(labels: &[(&str, &str)]) -> Completion {
        Completion {
            document: DocumentId::default(),
            server: ServerKey {
                language: "C".to_owned(),
                root: "/".into(),
            },
            encoding: PositionEncoding::Utf16,
            start: 0,
            items: labels
                .iter()
                .map(|(label, sort)| {
                    CompletionItem::from_lsp(&json!({"label": label, "sortText": sort})).unwrap()
                })
                .collect(),
            filtered: Vec::new(),
            selected: 0,
            filter: String::new(),
            incomplete: false,
        }
    }

    fn shown(completion: &Completion) -> Vec<&str> {
        completion.shown().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn filtrage_flou() {
        let mut c = completion(&[
            ("print_line", "2"),
            ("println", "1"),
            ("parse", "3"),
            ("max", "0"),
        ]);
        c.refilter("");
        assert_eq!(
            shown(&c),
            ["max", "println", "print_line", "parse"],
            "ordre du serveur"
        );
        c.refilter("prl");
        // « l » en début de mot (après « _ ») : meilleur score.
        assert_eq!(shown(&c), ["print_line", "println"]);
        // À score égal, la casse exacte d'abord.
        let mut cased = completion(&[("PRIu64", "PRIu64"), ("printf", "printf")]);
        cased.refilter("pr");
        assert_eq!(shown(&cased), ["printf", "PRIu64"]);
        c.refilter("zz");
        assert!(shown(&c).is_empty());
        c.refilter("p");
        c.move_selection(-1);
        assert_eq!(c.selected_item().unwrap().label, "parse", "en tournant");
    }

    #[test]
    fn proposition_lsp() {
        let item = CompletionItem::from_lsp(&json!({
            "label": "printf",
            "kind": 3,
            "detail": "int printf(const char *, ...)",
            "documentation": {"kind": "markdown", "value": "Écrit sur la sortie."},
            "insertTextFormat": 2,
            "textEdit": {"newText": "printf(${1:format})", "insert": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}}, "replace": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}}},
            "labelDetails": {"detail": "(const char *, ...)"},
        }))
        .unwrap();
        assert_eq!(item.kind, Some("fonction"));
        assert_eq!(item.insert_text, "printf(${1:format})");
        assert!(item.snippet);
        assert_eq!(
            item.range.as_ref().unwrap()["end"]["character"],
            2,
            "plage d'insertion"
        );
        assert_eq!(item.documentation.as_deref(), Some("Écrit sur la sortie."));
        assert_eq!(item.label_detail.as_deref(), Some("(const char *, ...)"));
        assert_eq!(word_start("    let x = pri"), 12);
        assert_eq!(word_start("a."), 2);
        assert_eq!(word_start("été"), 0);
    }
}
