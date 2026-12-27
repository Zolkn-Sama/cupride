//! Fonctions des serveurs de langage pour l'éditeur : complétion (et les suivantes).
//!
//! Chaque fonction envoie sa requête sans attendre ; la réponse est traitée par
//! [`Editor::poll_lsp`], qui vérifie qu'elle correspond encore à l'état de l'éditeur.

use cupride_text::{Edit, EditKind, Selection, Selections, TextBuffer};
use serde_json::{Value, json};

use super::sync::{position_at, range_of};
use super::{Pending, PositionEncoding, ServerKey, ServerState};
use crate::command::CommandError;
use crate::completion::{Completion, CompletionItem, is_word_char, replaced_range, word_start};
use crate::editor::{DocumentId, Editor};
use crate::snippet::{Snippet, SnippetSession};

/// Serveur d'un document : sa clé, l'URI du document, l'encodage et les capacités.
pub(crate) struct Target {
    pub(crate) key: ServerKey,
    pub(crate) uri: String,
    pub(crate) encoding: PositionEncoding,
    pub(crate) capabilities: Value,
}

/// Informations de survol d'un serveur : type, documentation…
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    /// Document et position du survol (début du mot survolé si le serveur le précise).
    pub document: DocumentId,
    pub offset: usize,
    /// Contenu, en Markdown.
    pub markdown: String,
    /// Demandées par la souris (sinon par le clavier, au curseur).
    pub from_mouse: bool,
}

/// Contenu d'un survol LSP (`MarkupContent`, `MarkedString` ou liste) en Markdown.
fn hover_markdown(contents: &Value) -> String {
    match contents {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(hover_markdown)
            .filter(|t| !t.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        Value::Object(object) => {
            let value = object
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match object.get("language").and_then(Value::as_str) {
                Some(language) => format!("```{language}\n{value}\n```"),
                None => value.to_owned(),
            }
        }
        _ => String::new(),
    }
}

impl Editor {
    /// Informations de survol reçues.
    pub fn hover(&self) -> Option<&Hover> {
        self.hover.as_ref()
    }

    /// Oublie les informations de survol (et ignore celles en route).
    pub fn clear_hover(&mut self) {
        self.hover = None;
        self.hover_generation += 1;
    }

    /// Demande les informations de survol à la position `offset` du document `document`
    /// (`from_mouse` : sous la souris). Sans serveur, ne fait rien (`false`).
    pub fn request_hover(&mut self, document: DocumentId, offset: usize, from_mouse: bool) -> bool {
        let Some(target) = self.lsp_target(document) else {
            return false;
        };
        if target.capabilities["hoverProvider"].is_null()
            || target.capabilities["hoverProvider"] == Value::Bool(false)
        {
            return false;
        }
        let Some(position) = self
            .document(document)
            .and_then(|d| position_at(d.buffer(), offset))
        else {
            return false;
        };
        self.hover_generation += 1;
        let params = json!({
            "textDocument": { "uri": target.uri },
            "position": position.to_json(target.encoding),
        });
        let pending = Pending::Hover {
            document,
            offset,
            generation: self.hover_generation,
            from_mouse,
        };
        self.lsp_send(&target.key, "textDocument/hover", params, pending)
    }

    /// Réponse à une demande de survol.
    pub(crate) fn hover_answer(
        &mut self,
        document: DocumentId,
        offset: usize,
        generation: u64,
        from_mouse: bool,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.hover_generation {
            return;
        }
        let Ok(value) = result else {
            return;
        };
        let markdown = hover_markdown(&value["contents"]);
        if markdown.trim().is_empty() {
            self.hover = None;
            if !from_mouse {
                self.notify(
                    crate::notifications::Level::Info,
                    "aucune information à cet endroit",
                );
            }
            return;
        }
        let encoding = self
            .lsp
            .documents
            .get(&document)
            .and_then(|open| self.lsp.servers.get(&open.server))
            .map(|s| s.encoding)
            .unwrap_or_default();
        let start = self
            .document(document)
            .and_then(|d| range_of(d.buffer(), &value["range"], encoding))
            .map_or(offset, |r| r.start);
        self.hover = Some(Hover {
            document,
            offset: start,
            markdown,
            from_mouse,
        });
    }

    /// Serveur prêt du document `id`, après lui avoir annoncé les dernières modifications.
    pub(crate) fn lsp_target(&mut self, id: DocumentId) -> Option<Target> {
        self.sync_lsp();
        let open = self.lsp.documents.get(&id)?;
        let server = self.lsp.servers.get(&open.server)?;
        (server.state == ServerState::Running).then(|| Target {
            key: open.server.clone(),
            uri: open.uri.clone(),
            encoding: server.encoding,
            capabilities: server.capabilities.clone(),
        })
    }

    /// Erreur à afficher quand le document actif n'a pas de serveur prêt.
    pub(crate) fn no_server_error(&self) -> CommandError {
        let language = self.active_document().and_then(|d| d.language());
        let starting = self.active_id().and_then(|id| {
            let open = self.lsp.documents.get(&id)?;
            let server = self.lsp.servers.get(&open.server)?;
            Some(server.state == ServerState::Starting)
        });
        CommandError::Failed(match (starting, language) {
            (Some(true), _) => "serveur de langage en cours de démarrage".to_owned(),
            (_, Some(language)) => format!("aucun serveur de langage pour {language}"),
            (_, None) => "langage du document inconnu : pas de serveur de langage".to_owned(),
        })
    }

    /// Paramètres `textDocument` et `position` au curseur principal du document `id`.
    pub(crate) fn position_params(&self, id: DocumentId, target: &Target) -> Option<Value> {
        let document = self.document(id)?;
        let head = document.selections().primary().head;
        let position = position_at(document.buffer(), head)?.to_json(target.encoding);
        Some(json!({ "textDocument": { "uri": target.uri }, "position": position }))
    }

    /// Envoie une requête au serveur `key`.
    pub(crate) fn lsp_send(
        &mut self,
        key: &ServerKey,
        method: &str,
        params: Value,
        pending: Pending,
    ) -> bool {
        self.lsp
            .servers
            .get_mut(key)
            .is_some_and(|server| server.request(method, params, pending))
    }

    // --- Complétion ---

    /// Propositions de complétion ouvertes.
    pub fn completion(&self) -> Option<&Completion> {
        self.completion.as_ref()
    }

    /// Demande des propositions au curseur du document actif. `trigger` : caractère qui les a
    /// déclenchées ; `explicit` : demandées par l'utilisateur (une erreur est alors signalée
    /// s'il n'y a pas de serveur).
    pub(crate) fn request_completion(
        &mut self,
        trigger: Option<char>,
        explicit: bool,
    ) -> Result<(), CommandError> {
        let Some(id) = self.active_id() else {
            return Err(CommandError::NoActiveDocument);
        };
        let Some(target) = self.lsp_target(id) else {
            return if explicit {
                Err(self.no_server_error())
            } else {
                Ok(())
            };
        };
        if target.capabilities["completionProvider"].is_null() {
            return if explicit {
                Err(CommandError::Failed(format!(
                    "le serveur de langage {} ne propose pas de complétion",
                    target.key.language
                )))
            } else {
                Ok(())
            };
        }
        let Some(mut params) = self.position_params(id, &target) else {
            return Ok(());
        };
        params["context"] = match trigger {
            Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string() }),
            None if self.completion.as_ref().is_some_and(|c| c.incomplete) => {
                json!({ "triggerKind": 3 })
            }
            None => json!({ "triggerKind": 1 }),
        };
        self.completion_generation += 1;
        let pending = Pending::Completion {
            document: id,
            generation: self.completion_generation,
        };
        self.lsp_send(&target.key, "textDocument/completion", params, pending);
        Ok(())
    }

    /// Caractères qui déclenchent la complétion dans le document actif.
    fn trigger_characters(&self) -> Vec<String> {
        let Some(id) = self.active_id() else {
            return Vec::new();
        };
        let Some(open) = self.lsp.documents.get(&id) else {
            return Vec::new();
        };
        self.lsp
            .servers
            .get(&open.server)
            .and_then(|s| {
                s.capabilities["completionProvider"]["triggerCharacters"]
                    .as_array()
                    .cloned()
            })
            .unwrap_or_default()
            .iter()
            .filter_map(|c| c.as_str().map(ToOwned::to_owned))
            .collect()
    }

    /// Le caractère `typed` vient d'être tapé : la complétion est demandée si c'est un
    /// caractère déclencheur, ou le début d'un mot (avec `[editor] completion_auto`).
    pub(crate) fn completion_after_typing(&mut self, typed: char) {
        let Some(document) = self.active_document() else {
            return;
        };
        let head = document.selections().primary().head;
        let buffer = document.buffer();
        let line_start = buffer
            .byte_to_line(head)
            .and_then(|l| buffer.line_to_byte(l))
            .unwrap_or(head);
        let before = buffer.slice(line_start..head).unwrap_or_default();
        let triggers = self.trigger_characters();
        if triggers
            .iter()
            .any(|t| !t.is_empty() && before.ends_with(t.as_str()))
        {
            let _ = self.request_completion(Some(typed), false);
            return;
        }
        let word = &before[word_start(&before)..];
        let starts_word =
            word.chars().count() == 1 && !word.starts_with(|c: char| c.is_ascii_digit());
        if self.completion.is_none()
            && is_word_char(typed)
            && starts_word
            && self.config().editor.completion_auto
        {
            let _ = self.request_completion(None, false);
        }
    }

    /// Réponse à une demande de propositions.
    pub(crate) fn completion_answer(
        &mut self,
        server: &ServerKey,
        document: DocumentId,
        generation: u64,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.completion_generation || self.active_id() != Some(document) {
            return;
        }
        let Ok(value) = result else {
            return;
        };
        let (list, incomplete) = match &value {
            Value::Array(items) => (items.clone(), false),
            Value::Object(_) => (
                value["items"].as_array().cloned().unwrap_or_default(),
                value["isIncomplete"].as_bool().unwrap_or(false),
            ),
            _ => (Vec::new(), false),
        };
        let items: Vec<CompletionItem> = list.iter().filter_map(CompletionItem::from_lsp).collect();
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        let Some(doc) = self.document(document) else {
            return;
        };
        let buffer = doc.buffer();
        let head = doc.selections().primary().head;
        let line_start = buffer
            .byte_to_line(head)
            .and_then(|l| buffer.line_to_byte(l))
            .unwrap_or(head);
        let before = buffer.slice(line_start..head).unwrap_or_default();
        // Début du mot : celui de la plage du serveur s'il en donne une, sinon celui du texte.
        let start = items
            .iter()
            .find_map(|i| i.range.as_ref())
            .and_then(|r| range_of(buffer, r, encoding))
            .map(|r| r.start)
            .filter(|s| *s <= head && *s >= line_start)
            .unwrap_or(line_start + word_start(&before));
        let filter = buffer.slice(start..head).unwrap_or_default();
        if items.is_empty() {
            self.completion = None;
            return;
        }
        let mut completion = Completion {
            document,
            server: server.clone(),
            encoding,
            start,
            items,
            filtered: Vec::new(),
            selected: 0,
            filter: String::new(),
            incomplete,
        };
        completion.refilter(&filter);
        self.completion = (!completion.filtered.is_empty()).then_some(completion);
        self.resolve_selected_completion();
    }

    /// Les propositions suivent la frappe : refiltrées, ou fermées si le curseur a quitté le mot.
    /// Un snippet dont le curseur a quitté les zones est fini.
    pub(crate) fn refresh_completion(&mut self) {
        // L'aide à la signature suit le curseur sur sa ligne ; elle se ferme ailleurs.
        if let Some(signature) = &self.signature {
            let same_line = self.active_id() == Some(signature.document)
                && self.document(signature.document).is_some_and(|d| {
                    let buffer = d.buffer();
                    let head = d.selections().primary().head;
                    buffer.byte_to_line(head).ok() == buffer.byte_to_line(signature.offset).ok()
                });
            if !same_line {
                self.close_signature();
            }
        }
        if let Some(id) = self.active_id()
            && let Some(document) = self.document_mut(id)
            && let Some(snippet) = &document.snippet
        {
            let head = document.selections().primary().head;
            if !snippet.contains(head) {
                document.snippet = None;
            }
        }
        let Some(completion) = &self.completion else {
            return;
        };
        let valid = self.active_id() == Some(completion.document);
        let filter = valid
            .then(|| self.document(completion.document))
            .flatten()
            .and_then(|document| {
                let head = document.selections().primary().head;
                (head >= completion.start)
                    .then(|| document.buffer().slice(completion.start..head).ok())
                    .flatten()
            })
            .filter(|f| f.chars().all(is_word_char));
        let Some(filter) = filter else {
            self.completion = None;
            return;
        };
        if filter == completion.filter {
            return;
        }
        let incomplete = completion.incomplete;
        if let Some(completion) = &mut self.completion {
            completion.refilter(&filter);
            if completion.filtered.is_empty() && !incomplete {
                self.completion = None;
            }
        }
        if incomplete {
            let _ = self.request_completion(None, false);
        }
        self.resolve_selected_completion();
    }

    /// Demande la documentation de la proposition choisie, si le serveur ne l'a pas donnée.
    pub(crate) fn resolve_selected_completion(&mut self) {
        let Some(completion) = &self.completion else {
            return;
        };
        let Some(index) = completion.selected_index() else {
            return;
        };
        let item = &completion.items[index];
        if item.resolved || (item.documentation.is_some() && item.detail.is_some()) {
            return;
        }
        let key = completion.server.clone();
        let resolvable = self.lsp.servers.get(&key).is_some_and(|s| {
            s.capabilities["completionProvider"]["resolveProvider"].as_bool() == Some(true)
        });
        let raw = item.raw.clone();
        if let Some(completion) = &mut self.completion {
            completion.items[index].resolved = true;
        }
        if resolvable {
            let pending = Pending::CompletionResolve {
                generation: self.completion_generation,
                index,
            };
            self.lsp_send(&key, "completionItem/resolve", raw, pending);
        }
    }

    /// Choisit la proposition `delta` rangs plus loin.
    pub(crate) fn move_completion(&mut self, delta: isize) {
        if let Some(completion) = &mut self.completion {
            completion.move_selection(delta);
        }
        self.resolve_selected_completion();
    }

    /// Insère la proposition choisie (ou celle de rang `index` parmi celles affichées) : son
    /// texte remplace le mot tapé, ses autres modifications (imports…) sont faites, et un
    /// snippet place le curseur dans sa première zone.
    pub(crate) fn accept_completion(&mut self, index: Option<usize>) -> Result<bool, CommandError> {
        let Some(completion) = self.completion.take() else {
            return Ok(false);
        };
        let shown = index.unwrap_or(completion.selected);
        let Some(&item_index) = completion.filtered.get(shown) else {
            return Ok(false);
        };
        let item = completion.items[item_index].clone();
        let Some(document) = self.document_mut(completion.document) else {
            return Ok(false);
        };
        let buffer = document.buffer();
        let head = document.selections().primary().head;
        let main = replaced_range(buffer, &item, completion.start, head, completion.encoding);
        let snippet = if item.snippet {
            Snippet::parse(&item.insert_text)
        } else {
            Snippet {
                text: item.insert_text.clone(),
                stops: Default::default(),
            }
        };
        // Toutes les modifications, en positions actuelles ; appliquées de la fin vers le début.
        let mut edits: Vec<(std::ops::Range<usize>, String, bool)> =
            vec![(main.clone(), snippet.text.clone(), true)];
        for edit in &item.additional_edits {
            if let Some(range) = range_of(buffer, &edit["range"], completion.encoding)
                && (range.end <= main.start || range.start >= main.end)
            {
                edits.push((
                    range,
                    edit["newText"].as_str().unwrap_or_default().to_owned(),
                    false,
                ));
            }
        }
        edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
        // Début du texte inséré, une fois les modifications d'avant lui faites.
        let shift: isize = edits
            .iter()
            .filter(|(r, _, main)| !main && r.end <= main_start(&edits))
            .map(|(r, text, _)| text.len() as isize - r.len() as isize)
            .sum();
        let inserted_at = main.start.saturating_add_signed(shift);
        document.transact(EditKind::Other, |buffer, tx| {
            for (range, text, _) in &edits {
                let edit = Edit::replace(buffer, range.clone(), text)?;
                tx.apply(buffer, edit)?;
            }
            Ok(())
        })?;
        let stops: Vec<Vec<std::ops::Range<usize>>> = snippet
            .ordered_stops()
            .into_iter()
            .map(|ranges| {
                ranges
                    .into_iter()
                    .map(|r| r.start + inserted_at..r.end + inserted_at)
                    .collect()
            })
            .collect();
        let first = stops.first().cloned().unwrap_or_default();
        let selections = Selections::from_vec(
            first
                .iter()
                .map(|r| Selection::new(r.start, r.end))
                .collect(),
            0,
        )
        .unwrap_or_else(|| Selections::cursor(inserted_at + snippet.text.len()));
        document.set_selections(selections);
        document.snippet = (stops.len() > 1).then_some(SnippetSession { stops, index: 0 });
        Ok(true)
    }

    /// Passe à la zone suivante (`forward`) ou précédente du snippet en cours. Renvoie `false`
    /// s'il n'y en a pas.
    pub(crate) fn snippet_step(&mut self, forward: bool) -> bool {
        let Some(id) = self.active_id() else {
            return false;
        };
        let Some(document) = self.document_mut(id) else {
            return false;
        };
        let Some(mut snippet) = document.snippet.take() else {
            return false;
        };
        if forward {
            snippet.index += 1;
        } else {
            snippet.index = snippet.index.saturating_sub(1);
        }
        let ranges = snippet.current().to_vec();
        if let Some(selections) = Selections::from_vec(
            ranges
                .iter()
                .map(|r| Selection::new(r.start, r.end))
                .collect(),
            0,
        ) {
            document.set_selections(selections);
        }
        // La dernière zone (la fin) atteinte : le snippet est fini.
        if !snippet.is_last() {
            document.snippet = Some(snippet);
        }
        true
    }
}

/// Début de la modification principale.
fn main_start(edits: &[(std::ops::Range<usize>, String, bool)]) -> usize {
    edits
        .iter()
        .find(|(_, _, main)| *main)
        .map_or(0, |(r, _, _)| r.start)
}

// --- Navigation : définitions, références, symboles du projet ---

/// Ce que l'on cherche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationKind {
    Definition,
    Declaration,
    Implementation,
    TypeDefinition,
    References,
}

impl LocationKind {
    fn method(self) -> &'static str {
        match self {
            Self::Definition => "textDocument/definition",
            Self::Declaration => "textDocument/declaration",
            Self::Implementation => "textDocument/implementation",
            Self::TypeDefinition => "textDocument/typeDefinition",
            Self::References => "textDocument/references",
        }
    }

    fn capability(self) -> &'static str {
        match self {
            Self::Definition => "definitionProvider",
            Self::Declaration => "declarationProvider",
            Self::Implementation => "implementationProvider",
            Self::TypeDefinition => "typeDefinitionProvider",
            Self::References => "referencesProvider",
        }
    }

    /// Nom au pluriel, pour les messages.
    fn plural(self) -> &'static str {
        match self {
            Self::Definition => "définitions",
            Self::Declaration => "déclarations",
            Self::Implementation => "implémentations",
            Self::TypeDefinition => "définitions de type",
            Self::References => "références",
        }
    }
}

/// Emplacements d'une réponse LSP (`Location`, liste de `Location` ou de `LocationLink`).
fn lsp_locations(value: &Value) -> Vec<(std::path::PathBuf, Value)> {
    let items = match value {
        Value::Array(items) => items.clone(),
        Value::Object(_) => vec![value.clone()],
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            let (uri, range) = if item["targetUri"].is_string() {
                (&item["targetUri"], &item["targetSelectionRange"])
            } else {
                (&item["uri"], &item["range"])
            };
            Some((super::uri::uri_to_path(uri.as_str()?)?, range.clone()))
        })
        .collect()
}

/// Un symbole du projet.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: &'static str,
    /// Conteneur (module, classe…).
    pub container: Option<String>,
    pub path: std::path::PathBuf,
    pub(crate) range: Value,
    pub(crate) encoding: PositionEncoding,
}

/// Genre d'un symbole (`SymbolKind`).
fn symbol_kind(kind: Option<u64>) -> &'static str {
    match kind.unwrap_or(0) {
        1 => "fichier",
        2 => "module",
        3 => "espace de noms",
        4 => "paquet",
        5 => "classe",
        6 => "méthode",
        7 => "propriété",
        8 => "champ",
        9 => "constructeur",
        10 => "énumération",
        11 => "interface",
        12 => "fonction",
        13 => "variable",
        14 => "constante",
        22 => "variante",
        23 => "structure",
        26 => "paramètre de type",
        _ => "symbole",
    }
}

impl Editor {
    /// Mot sous le curseur du document actif (pour les titres).
    pub(crate) fn word_at_cursor(&self) -> String {
        let Some(document) = self.active_document() else {
            return String::new();
        };
        let head = document.selections().primary().head;
        cupride_text::movement::word_range(document.buffer(), head)
            .ok()
            .and_then(|r| document.buffer().slice(r).ok())
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    /// Demande les emplacements `kind` du symbole sous le curseur.
    pub(crate) fn request_locations(&mut self, kind: LocationKind) -> Result<(), CommandError> {
        let id = self.active_id().ok_or(CommandError::NoActiveDocument)?;
        let target = self.lsp_target(id).ok_or_else(|| self.no_server_error())?;
        let capability = &target.capabilities[kind.capability()];
        if capability.is_null() || *capability == Value::Bool(false) {
            return Err(CommandError::Failed(format!(
                "le serveur de langage {} ne cherche pas les {}",
                target.key.language,
                kind.plural()
            )));
        }
        let mut params = self
            .position_params(id, &target)
            .ok_or(CommandError::NoActiveDocument)?;
        if kind == LocationKind::References {
            params["context"] = json!({ "includeDeclaration": true });
        }
        self.locations_generation += 1;
        let pending = Pending::Locations {
            kind,
            symbol: self.word_at_cursor(),
            generation: self.locations_generation,
        };
        self.lsp_send(&target.key, kind.method(), params, pending);
        Ok(())
    }

    /// Va à l'emplacement LSP `range` du fichier `path` (positions en `encoding`).
    pub(crate) fn open_lsp_location(
        &mut self,
        path: &std::path::Path,
        range: &Value,
        encoding: PositionEncoding,
    ) -> bool {
        let Ok(id) = self.load(path) else {
            return false;
        };
        self.record_jump();
        self.show_document(id);
        if let Some(document) = self.document_mut(id) {
            let offset =
                super::sync::offset_of(document.buffer(), &range["start"], encoding).unwrap_or(0);
            document.set_selections(Selections::cursor(offset));
        }
        true
    }

    /// Réponse à une demande d'emplacements : un seul, on y va ; plusieurs, ils s'affichent dans
    /// le panneau des références.
    pub(crate) fn locations_answer(
        &mut self,
        server: &ServerKey,
        kind: LocationKind,
        symbol: &str,
        generation: u64,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.locations_generation {
            return;
        }
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        let locations = match result {
            Ok(value) => lsp_locations(&value),
            Err(error) => {
                self.notify(crate::notifications::Level::Warning, error.message);
                return;
            }
        };
        match locations.as_slice() {
            [] => {
                self.notify(
                    crate::notifications::Level::Info,
                    format!(
                        "aucune {} trouvée pour « {symbol} »",
                        kind.plural().trim_end_matches('s')
                    ),
                );
            }
            [(path, range)] if kind != LocationKind::References => {
                self.open_lsp_location(&path.clone(), &range.clone(), encoding);
                self.flush_events();
            }
            _ => {
                let count = locations.len();
                let title = format!("{count} {} de « {symbol} »", kind.plural());
                self.references = self.build_location_list(title, &locations, encoding);
                self.show_side_panel(crate::layout::PanelKind::REFERENCES, 0.3);
                self.flush_events();
            }
        }
    }

    /// Liste d'emplacements (avec le texte de chaque ligne) pour un panneau.
    fn build_location_list(
        &self,
        title: String,
        locations: &[(std::path::PathBuf, Value)],
        encoding: PositionEncoding,
    ) -> crate::diagnostics::LocationList {
        use crate::diagnostics::{Location, LocationFile, LocationList};

        let mut files: Vec<LocationFile> = Vec::new();
        let mut contents: std::collections::HashMap<std::path::PathBuf, cupride_text::Rope> =
            std::collections::HashMap::new();
        for (path, range) in locations {
            let text = contents.entry(path.clone()).or_insert_with(|| {
                match self.find_by_path(path).and_then(|id| self.document(id)) {
                    Some(document) => document.buffer().clone(),
                    None => cupride_text::Rope::from_text(
                        &std::fs::read_to_string(path).unwrap_or_default(),
                    ),
                }
            });
            let offset = super::sync::offset_of(text, &range["start"], encoding).unwrap_or(0);
            let line = text.byte_to_line(offset).unwrap_or(0);
            let location = Location {
                line: line + 1,
                column: crate::diagnostics::char_column(text, offset),
                text: text.line(line).unwrap_or_default().trim().to_owned(),
                severity: None,
            };
            match files.iter_mut().find(|f| &f.path == path) {
                Some(file) => file.items.push(location),
                None => files.push(LocationFile {
                    path: path.clone(),
                    items: vec![location],
                }),
            }
        }
        for file in &mut files {
            file.items.sort_by_key(|l| (l.line, l.column));
        }
        LocationList {
            title,
            files,
            generation: self.locations_generation,
        }
    }

    /// Symboles du projet reçus pour la dernière demande.
    pub fn workspace_symbols(&self) -> &[WorkspaceSymbol] {
        &self.workspace_symbols
    }

    /// Demande aux serveurs prêts les symboles du projet qui correspondent à `query`. Renvoie
    /// `false` si aucun serveur ne les cherche.
    pub fn request_workspace_symbols(&mut self, query: &str) -> bool {
        self.sync_lsp();
        self.workspace_symbols_generation += 1;
        let generation = self.workspace_symbols_generation;
        self.workspace_symbols.clear();
        let keys: Vec<ServerKey> = self
            .lsp
            .servers
            .values()
            .filter(|s| s.state == ServerState::Running)
            .filter(|s| {
                let capability = &s.capabilities["workspaceSymbolProvider"];
                !capability.is_null() && *capability != Value::Bool(false)
            })
            .map(|s| s.key.clone())
            .collect();
        for key in &keys {
            self.lsp_send(
                key,
                "workspace/symbol",
                json!({ "query": query }),
                Pending::WorkspaceSymbols { generation },
            );
        }
        !keys.is_empty()
    }

    /// Réponse d'un serveur aux symboles du projet : ajoutée à celles des autres serveurs.
    pub(crate) fn workspace_symbols_answer(
        &mut self,
        server: &ServerKey,
        generation: u64,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.workspace_symbols_generation {
            return;
        }
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        let Ok(Value::Array(items)) = result else {
            return;
        };
        self.workspace_symbols
            .extend(items.iter().filter_map(|item| {
                let location = &item["location"];
                Some(WorkspaceSymbol {
                    name: item["name"].as_str()?.to_owned(),
                    kind: symbol_kind(item["kind"].as_u64()),
                    container: item["containerName"]
                        .as_str()
                        .filter(|c| !c.is_empty())
                        .map(ToOwned::to_owned),
                    path: super::uri::uri_to_path(location["uri"].as_str()?)?,
                    range: location["range"].clone(),
                    encoding,
                })
            }));
    }

    /// Va au symbole du projet de rang `index`.
    pub fn open_workspace_symbol(&mut self, index: usize) -> bool {
        let Some(symbol) = self.workspace_symbols.get(index).cloned() else {
            return false;
        };
        let opened = self.open_lsp_location(&symbol.path, &symbol.range, symbol.encoding);
        self.flush_events();
        opened
    }
}

// --- Renommage et actions de code ---

impl Editor {
    /// Demande le renommage du symbole sous le curseur en `new` ; les modifications sont montrées
    /// en aperçu (`apply` : appliquées tout de suite).
    pub(crate) fn request_rename(&mut self, new: &str, apply: bool) -> Result<(), CommandError> {
        let id = self.active_id().ok_or(CommandError::NoActiveDocument)?;
        let target = self.lsp_target(id).ok_or_else(|| self.no_server_error())?;
        let capability = &target.capabilities["renameProvider"];
        if capability.is_null() || *capability == Value::Bool(false) {
            return Err(CommandError::Failed(format!(
                "le serveur de langage {} ne renomme pas",
                target.key.language
            )));
        }
        let mut params = self
            .position_params(id, &target)
            .ok_or(CommandError::NoActiveDocument)?;
        params["newName"] = json!(new);
        self.locations_generation += 1;
        let pending = Pending::Rename {
            old: self.word_at_cursor(),
            new: new.to_owned(),
            generation: self.locations_generation,
            apply,
        };
        self.lsp_send(&target.key, "textDocument/rename", params, pending);
        Ok(())
    }

    /// Réponse au renommage : aperçu dans le panneau des références, ou modifications faites.
    pub(crate) fn rename_answer(
        &mut self,
        server: &ServerKey,
        old: &str,
        new: &str,
        generation: u64,
        apply: bool,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.locations_generation {
            return;
        }
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                self.notify(
                    crate::notifications::Level::Warning,
                    format!("renommage impossible : {}", error.message),
                );
                return;
            }
        };
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        let change = super::workspace_edit::WorkspaceChange::from_lsp(&value, encoding);
        if change.is_empty() {
            self.notify(
                crate::notifications::Level::Info,
                format!("rien à renommer pour « {old} »"),
            );
            return;
        }
        if apply {
            match self.apply_change(&change) {
                Ok((count, files)) => {
                    self.notify(
                        crate::notifications::Level::Info,
                        format!("« {old} » renommé en « {new} » : {count} modification(s) dans {files} fichier(s)"),
                    );
                }
                Err(error) => {
                    self.notify(crate::notifications::Level::Error, error.to_string());
                }
            }
            return;
        }
        let title = format!(
            "Renommer « {old} » en « {new} » : {} modification(s) dans {} fichier(s) — lsp apply pour appliquer",
            change.count(),
            change.files.len()
        );
        self.references = self.preview_change(title, &change);
        self.pending_change = Some(change);
        self.show_side_panel(crate::layout::PanelKind::REFERENCES, 0.3);
        self.flush_events();
    }

    /// Applique les modifications en aperçu.
    pub(crate) fn apply_pending_change(&mut self) -> Result<(usize, usize), CommandError> {
        let change = self.pending_change.take().ok_or_else(|| {
            CommandError::Failed("aucune modification en aperçu : « lsp rename <nom> »".to_owned())
        })?;
        let applied = self.apply_change(&change)?;
        self.references = crate::diagnostics::LocationList {
            title: format!(
                "{} modification(s) appliquée(s) dans {} fichier(s)",
                applied.0, applied.1
            ),
            files: Vec::new(),
            generation: self.locations_generation + 1,
        };
        Ok(applied)
    }

    /// Demande les actions de code à la sélection principale (avec ses diagnostics).
    pub(crate) fn request_code_actions(&mut self) -> Result<(), CommandError> {
        let id = self.active_id().ok_or(CommandError::NoActiveDocument)?;
        let target = self.lsp_target(id).ok_or_else(|| self.no_server_error())?;
        let capability = &target.capabilities["codeActionProvider"];
        if capability.is_null() || *capability == Value::Bool(false) {
            return Err(CommandError::Failed(format!(
                "le serveur de langage {} ne propose pas d'actions de code",
                target.key.language
            )));
        }
        let document = self.document(id).ok_or(CommandError::NoActiveDocument)?;
        let buffer = document.buffer();
        let selection = document.selections().primary().range();
        let range = super::sync::lsp_range(buffer, selection.clone(), target.encoding)
            .ok_or(CommandError::NoActiveDocument)?;
        // Diagnostics qui touchent la sélection (ou sa ligne).
        let line = buffer.byte_to_line(selection.start).unwrap_or(0);
        let diagnostics: Vec<Value> = document
            .path()
            .map(|p| self.diagnostics.for_path(p))
            .unwrap_or_default()
            .iter()
            .filter(|d| {
                d.byte_range(buffer)
                    .is_some_and(|r| r.start <= selection.end && selection.start <= r.end)
                    || d.line == line
            })
            .map(|d| d.raw.clone())
            .collect();
        let params = json!({
            "textDocument": { "uri": target.uri },
            "range": range,
            "context": { "diagnostics": diagnostics },
        });
        self.locations_generation += 1;
        let pending = Pending::CodeActions {
            generation: self.locations_generation,
        };
        self.lsp_send(&target.key, "textDocument/codeAction", params, pending);
        Ok(())
    }

    /// Réponse aux actions de code : gardées, et proposées dans un sélecteur.
    pub(crate) fn code_actions_answer(
        &mut self,
        server: &ServerKey,
        generation: u64,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.locations_generation {
            return;
        }
        let actions: Vec<(ServerKey, String, Value)> = result
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|a| a["disabled"].is_null())
            .filter_map(|a| Some((server.clone(), a["title"].as_str()?.to_owned(), a.clone())))
            .collect();
        if actions.is_empty() {
            self.code_actions.clear();
            self.notify(
                crate::notifications::Level::Info,
                "aucune action de code ici",
            );
            return;
        }
        self.code_actions = actions;
        self.request_ui(crate::UiRequest::CodeActions);
    }

    /// Actions de code reçues : titre et genre.
    pub fn code_actions(&self) -> Vec<(String, Option<String>)> {
        self.code_actions
            .iter()
            .map(|(_, title, raw)| (title.clone(), raw["kind"].as_str().map(ToOwned::to_owned)))
            .collect()
    }

    /// Applique l'action de code de rang `index`.
    pub fn apply_code_action(&mut self, index: usize) -> Result<(), CommandError> {
        let (server, _, action) =
            self.code_actions.get(index).cloned().ok_or_else(|| {
                CommandError::Failed("aucune action de code de ce rang".to_owned())
            })?;
        let resolvable = self.lsp.servers.get(&server).is_some_and(|s| {
            s.capabilities["codeActionProvider"]["resolveProvider"].as_bool() == Some(true)
        });
        // Action sans modification ni commande : complétée par le serveur d'abord.
        if action["edit"].is_null() && action["command"].is_null() && resolvable {
            self.lsp_send(
                &server,
                "codeAction/resolve",
                action,
                Pending::CodeActionResolve,
            );
            return Ok(());
        }
        self.run_code_action(&server, &action);
        Ok(())
    }

    /// Fait l'action de code `action` : ses modifications, puis sa commande.
    pub(crate) fn run_code_action(&mut self, server: &ServerKey, action: &Value) {
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        if action["edit"].is_object() {
            let change =
                super::workspace_edit::WorkspaceChange::from_lsp(&action["edit"], encoding);
            if let Err(error) = self.apply_change(&change) {
                self.notify(crate::notifications::Level::Error, error.to_string());
            }
        }
        // Une `Command` seule, ou la commande d'une `CodeAction`.
        let command = if action["command"].is_string() {
            action.clone()
        } else {
            action["command"].clone()
        };
        if let Some(name) = command["command"].as_str() {
            let params = json!({ "command": name, "arguments": command["arguments"].clone() });
            self.lsp_send(
                server,
                "workspace/executeCommand",
                params,
                Pending::ExecuteCommand,
            );
        }
    }
}

// --- Mise en forme ---

/// Attente au plus de la mise en forme avant un enregistrement : au-delà, le document est
/// enregistré tel quel.
pub const FORMAT_ON_SAVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

impl Editor {
    /// Demande la mise en forme du document `id` (de sa sélection principale si `selection` et
    /// qu'elle n'est pas vide) ; `save` : enregistré ensuite. Renvoie `false` si le serveur ne
    /// met pas en forme.
    pub(crate) fn request_format(
        &mut self,
        id: DocumentId,
        selection: bool,
        save: bool,
    ) -> Result<bool, CommandError> {
        let Some(target) = self.lsp_target(id) else {
            return Ok(false);
        };
        let document = self.document(id).ok_or(CommandError::NoActiveDocument)?;
        let indent = document.indent();
        let options = json!({
            "tabSize": indent.width,
            "insertSpaces": !indent.tabs,
            "trimTrailingWhitespace": true,
            "insertFinalNewline": true,
        });
        let range = document.selections().primary().range();
        let provides = |name: &str| {
            let capability = &target.capabilities[name];
            !capability.is_null() && *capability != Value::Bool(false)
        };
        let (method, params) = if selection
            && !range.is_empty()
            && provides("documentRangeFormattingProvider")
        {
            let lsp = super::sync::lsp_range(document.buffer(), range, target.encoding)
                .ok_or(CommandError::NoActiveDocument)?;
            (
                "textDocument/rangeFormatting",
                json!({ "textDocument": { "uri": target.uri }, "range": lsp, "options": options }),
            )
        } else if provides("documentFormattingProvider") {
            (
                "textDocument/formatting",
                json!({ "textDocument": { "uri": target.uri }, "options": options }),
            )
        } else {
            return Ok(false);
        };
        let pending = Pending::Format {
            document: id,
            revision: document.revision(),
            save,
        };
        if save {
            self.format_saves
                .push((id, std::time::Instant::now() + FORMAT_ON_SAVE_TIMEOUT));
        }
        Ok(self.lsp_send(&target.key, method, params, pending))
    }

    /// Réponse à une mise en forme : modifications faites (si le document n'a pas changé
    /// entre-temps), puis enregistrement s'il était demandé.
    pub(crate) fn format_answer(
        &mut self,
        server: &ServerKey,
        id: DocumentId,
        revision: u64,
        save: bool,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        let waiting = self.format_saves.iter().any(|(d, _)| *d == id);
        if save && !waiting {
            // Enregistré entre-temps (attente dépassée).
            return;
        }
        if let (Ok(Value::Array(edits)), Some(document)) = (&result, self.document_mut(id))
            && document.revision() == revision
        {
            let mut edits: Vec<(std::ops::Range<usize>, String)> = edits
                .iter()
                .filter_map(|e| {
                    Some((
                        range_of(document.buffer(), &e["range"], encoding)?,
                        e["newText"].as_str()?.to_owned(),
                    ))
                })
                .collect();
            edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
            let applied = document.transact(EditKind::Other, |buffer, tx| {
                for (range, text) in &edits {
                    let edit = Edit::replace(buffer, range.clone(), text)?;
                    tx.apply(buffer, edit)?;
                }
                Ok(())
            });
            if let Err(error) = applied {
                self.notify(
                    crate::notifications::Level::Warning,
                    format!("mise en forme impossible : {error}"),
                );
            }
        } else if let Err(error) = &result {
            self.notify(
                crate::notifications::Level::Warning,
                format!("mise en forme impossible : {}", error.message),
            );
        }
        if save {
            self.format_saves.retain(|(d, _)| *d != id);
            self.save_after_format(id);
        }
        self.flush_events();
    }

    /// Enregistre le document `id` (après sa mise en forme, ou l'attente dépassée).
    fn save_after_format(&mut self, id: DocumentId) {
        let Some(document) = self.document_mut(id) else {
            return;
        };
        let name = document.display_name();
        match document.save() {
            Ok(()) => {
                self.notify(
                    crate::notifications::Level::Info,
                    format!("« {name} » mis en forme et enregistré"),
                );
            }
            Err(error) => {
                self.notify(crate::notifications::Level::Error, error.to_string());
            }
        }
    }

    /// Prochain instant où une attente des serveurs expire (mise en forme avant enregistrement).
    pub fn lsp_deadline(&self) -> Option<std::time::Instant> {
        self.format_saves.iter().map(|(_, at)| *at).min()
    }

    /// Les attentes expirées à `now` : les documents dont la mise en forme n'est pas arrivée sont
    /// enregistrés tels quels. Renvoie `true` s'il s'est passé quelque chose.
    pub fn lsp_timeouts(&mut self, now: std::time::Instant) -> bool {
        let expired: Vec<DocumentId> = self
            .format_saves
            .iter()
            .filter(|(_, at)| *at <= now)
            .map(|(id, _)| *id)
            .collect();
        self.format_saves.retain(|(_, at)| *at > now);
        for id in &expired {
            self.save_after_format(*id);
        }
        if !expired.is_empty() {
            self.flush_events();
        }
        !expired.is_empty()
    }
}

// --- Aide à la signature et indices dans le texte ---

/// Aide à la signature : la signature de l'appel en cours, et son paramètre actif.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureHelp {
    pub document: DocumentId,
    /// Position du curseur à la demande.
    pub offset: usize,
    /// Signature (`fn f(a: u8, b: u16)`).
    pub label: String,
    /// Paramètre actif, en octets dans `label`.
    pub active: Option<std::ops::Range<usize>>,
    /// Documentation du paramètre actif, puis de la signature (Markdown).
    pub documentation: Option<String>,
    /// Signatures proposées (surcharges) : rang de celle-ci, et nombre.
    pub overload: (usize, usize),
}

/// Plage en octets dans `label` d'un paramètre LSP : texte (première occurrence) ou décalages
/// UTF-16.
fn parameter_range(label: &str, parameter: &Value) -> Option<std::ops::Range<usize>> {
    match &parameter["label"] {
        Value::String(text) => {
            let start = label.find(text.as_str())?;
            Some(start..start + text.len())
        }
        Value::Array(offsets) => {
            let utf16 = |unit: u64| -> Option<usize> {
                let mut units = 0u64;
                for (index, c) in label.char_indices() {
                    if units >= unit {
                        return Some(index);
                    }
                    units += c.len_utf16() as u64;
                }
                (units >= unit).then_some(label.len())
            };
            Some(utf16(offsets.first()?.as_u64()?)?..utf16(offsets.get(1)?.as_u64()?)?)
        }
        _ => None,
    }
}

impl Editor {
    /// Aide à la signature affichée.
    pub fn signature(&self) -> Option<&SignatureHelp> {
        self.signature.as_ref()
    }

    /// Ferme l'aide à la signature.
    pub fn close_signature(&mut self) {
        self.signature = None;
        self.signature_generation += 1;
    }

    /// Demande l'aide à la signature au curseur du document actif.
    pub(crate) fn request_signature(&mut self, explicit: bool) -> Result<(), CommandError> {
        let id = self.active_id().ok_or(CommandError::NoActiveDocument)?;
        let Some(target) = self.lsp_target(id) else {
            return if explicit {
                Err(self.no_server_error())
            } else {
                Ok(())
            };
        };
        if target.capabilities["signatureHelpProvider"].is_null() {
            return if explicit {
                Err(CommandError::Failed(format!(
                    "le serveur de langage {} ne donne pas les signatures",
                    target.key.language
                )))
            } else {
                Ok(())
            };
        }
        let Some(mut params) = self.position_params(id, &target) else {
            return Ok(());
        };
        params["context"] = json!({
            "triggerKind": if explicit { 1 } else { 2 },
            "isRetrigger": self.signature.is_some(),
        });
        self.signature_generation += 1;
        let pending = Pending::Signature {
            document: id,
            generation: self.signature_generation,
        };
        self.lsp_send(&target.key, "textDocument/signatureHelp", params, pending);
        Ok(())
    }

    /// Le caractère `typed` vient d'être tapé : l'aide à la signature est demandée après un
    /// caractère qui la déclenche, ou mise à jour si elle est ouverte.
    pub(crate) fn signature_after_typing(&mut self, typed: char) {
        let Some(id) = self.active_id() else {
            return;
        };
        let Some(open) = self.lsp.documents.get(&id) else {
            return;
        };
        let Some(server) = self.lsp.servers.get(&open.server) else {
            return;
        };
        let provider = &server.capabilities["signatureHelpProvider"];
        let listed = |key: &str| {
            provider[key]
                .as_array()
                .into_iter()
                .flatten()
                .any(|c| c.as_str() == Some(typed.encode_utf8(&mut [0; 4])))
        };
        if listed("triggerCharacters") || listed("retriggerCharacters") || self.signature.is_some()
        {
            let _ = self.request_signature(false);
        }
    }

    /// Réponse à l'aide à la signature : vide, elle se ferme (le curseur a quitté l'appel).
    pub(crate) fn signature_answer(
        &mut self,
        document: DocumentId,
        generation: u64,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        if generation != self.signature_generation || self.active_id() != Some(document) {
            return;
        }
        let value = result.unwrap_or(Value::Null);
        let signatures = value["signatures"].as_array().cloned().unwrap_or_default();
        let index = value["activeSignature"].as_u64().unwrap_or(0) as usize;
        let Some(signature) = signatures.get(index).or(signatures.first()) else {
            self.signature = None;
            return;
        };
        let Some(label) = signature["label"].as_str().map(ToOwned::to_owned) else {
            self.signature = None;
            return;
        };
        let parameters = signature["parameters"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let active = signature["activeParameter"]
            .as_u64()
            .or(value["activeParameter"].as_u64())
            .unwrap_or(0) as usize;
        let parameter = parameters.get(active);
        let mut documentation: Vec<String> = Vec::new();
        if let Some(doc) = parameter.and_then(|p| documentation_text_value(&p["documentation"])) {
            documentation.push(doc);
        }
        if let Some(doc) = documentation_text_value(&signature["documentation"]) {
            documentation.push(doc);
        }
        let offset = self
            .document(document)
            .map_or(0, |d| d.selections().primary().head);
        self.signature = Some(SignatureHelp {
            document,
            offset,
            active: parameter.and_then(|p| parameter_range(&label, p)),
            label,
            documentation: (!documentation.is_empty()).then(|| documentation.join("\n\n")),
            overload: (index.min(signatures.len() - 1), signatures.len()),
        });
    }

    /// Indices dans le texte activés.
    pub fn inlay_hints_enabled(&self) -> bool {
        self.inlay_override
            .unwrap_or(self.config().view.inlay_hints)
    }

    /// Demande les indices des documents dont le texte a changé depuis la dernière demande (un
    /// seul en vol par document).
    pub(crate) fn request_inlay_hints(&mut self) {
        if !self.inlay_hints_enabled() {
            return;
        }
        let ids: Vec<DocumentId> = self
            .documents()
            .filter(|(_, d)| d.inlay_requested != Some(d.revision()))
            .map(|(id, _)| id)
            .collect();
        for id in ids {
            let Some(open) = self.lsp.documents.get(&id).cloned() else {
                continue;
            };
            let Some(server) = self.lsp.servers.get(&open.server) else {
                continue;
            };
            if server.state != ServerState::Running {
                continue;
            }
            let capability = &server.capabilities["inlayHintProvider"];
            if capability.is_null() || *capability == Value::Bool(false) {
                continue;
            }
            let encoding = server.encoding;
            let Some(document) = self.document_mut(id) else {
                continue;
            };
            let revision = document.revision();
            let end = document.buffer().len_bytes();
            let Some(range) = super::sync::lsp_range(document.buffer(), 0..end, encoding) else {
                continue;
            };
            document.inlay_requested = Some(revision);
            let params = json!({ "textDocument": { "uri": open.uri }, "range": range });
            self.lsp_send(
                &open.server,
                "textDocument/inlayHint",
                params,
                Pending::InlayHints {
                    document: id,
                    revision,
                },
            );
        }
    }

    /// Réponse aux indices : gardés si le texte n'a pas changé entre-temps (sinon redemandés).
    pub(crate) fn inlay_hints_answer(
        &mut self,
        server: &ServerKey,
        id: DocumentId,
        revision: u64,
        result: Result<Value, cupride_lsp::ResponseError>,
    ) {
        let encoding = self
            .lsp
            .servers
            .get(server)
            .map(|s| s.encoding)
            .unwrap_or_default();
        let Some(document) = self.document_mut(id) else {
            return;
        };
        if document.revision() != revision {
            // Périmés : une nouvelle demande partira.
            document.inlay_requested = None;
            return;
        }
        let Ok(Value::Array(items)) = result else {
            return;
        };
        let hints = items
            .iter()
            .filter_map(|hint| {
                let offset =
                    super::sync::offset_of(document.buffer(), &hint["position"], encoding)?;
                let label = match &hint["label"] {
                    Value::String(text) => text.clone(),
                    Value::Array(parts) => {
                        parts.iter().filter_map(|p| p["value"].as_str()).collect()
                    }
                    _ => return None,
                };
                let left = if hint["paddingLeft"].as_bool() == Some(true) {
                    " "
                } else {
                    ""
                };
                let right = if hint["paddingRight"].as_bool() == Some(true) {
                    " "
                } else {
                    ""
                };
                Some((offset, format!("{left}{label}{right}")))
            })
            .collect();
        document.set_inlay_hints(hints);
    }

    /// Active, coupe ou bascule (`None`) les indices pour la session.
    pub(crate) fn set_inlay_hints(&mut self, enabled: Option<bool>) -> bool {
        let enabled = enabled.unwrap_or(!self.inlay_hints_enabled());
        self.inlay_override = Some(enabled);
        let ids: Vec<DocumentId> = self.documents().map(|(id, _)| id).collect();
        for id in ids {
            if let Some(document) = self.document_mut(id) {
                document.set_inlay_hints(Vec::new());
                document.inlay_requested = None;
            }
        }
        self.request_inlay_hints();
        enabled
    }
}

/// Texte d'une documentation (texte brut ou `MarkupContent`).
fn documentation_text_value(value: &Value) -> Option<String> {
    crate::completion::documentation_text(value)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::parameter_range;

    #[test]
    fn parametre_actif() {
        let label = "f(é: u8, b: &str)";
        assert_eq!(
            parameter_range(label, &json!({"label": "b: &str"})),
            Some(10..17)
        );
        // Décalages UTF-16 : « é » compte une unité, deux octets.
        let range = parameter_range(label, &json!({"label": [2, 7]})).unwrap();
        assert_eq!(&label[range], "é: u8");
        assert_eq!(parameter_range(label, &json!({"label": "absent"})), None);
    }
}
