//! Inspection du programme arrêté : arbre des variables (portées et variables dépliables),
//! expressions surveillées, évaluation dans la console, valeur au survol.

use std::collections::BTreeSet;

use cupride_dap::{State, Variable};
use cupride_text::TextBuffer;

use super::{ConsoleKind, Debugger};
use crate::editor::{DocumentId, Editor};

/// Profondeur maximale de l'arbre des variables (structures cycliques).
const MAX_DEPTH: u32 = 12;

/// Expression surveillée, réévaluée à chaque arrêt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    /// Expression.
    pub expression: String,
    /// Numéro de sa dernière évaluation.
    token: Option<u64>,
}

/// Évaluation demandée au survol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverEvaluation {
    /// Document survolé.
    pub document: DocumentId,
    /// Position survolée.
    pub offset: usize,
    /// Étendue (octets) de l'expression évaluée.
    pub range: std::ops::Range<usize>,
    /// Expression.
    pub expression: String,
    token: u64,
}

/// Ligne de l'arbre des variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableRow {
    /// Profondeur (0 : portée).
    pub depth: u32,
    /// Nom (ou nom de la portée).
    pub name: String,
    /// Valeur (vide pour une portée).
    pub value: String,
    /// Type.
    pub type_name: Option<String>,
    /// Chemin du nœud (`Locals/v/[0]`), pour le déplier.
    pub path: String,
    /// A des enfants.
    pub expandable: bool,
    /// Déplié.
    pub open: bool,
    /// Enfants demandés, pas encore arrivés.
    pub loading: bool,
}

/// État de l'inspection, dans le [`Debugger`].
#[derive(Debug, Clone, Default)]
pub(crate) struct Inspection {
    pub(crate) watches: Vec<Watch>,
    /// Évaluations de la console en attente de leur résultat.
    pub(crate) console: Vec<u64>,
    pub(crate) hover: Option<HoverEvaluation>,
    /// Nœuds de l'arbre dont l'état (déplié ou non) diffère de celui par défaut.
    pub(crate) toggled: BTreeSet<String>,
}

impl Debugger {
    /// Expressions surveillées, avec le résultat de leur dernière évaluation (`None` : pas de
    /// session arrêtée, ou pas encore de réponse).
    pub fn watches(&self) -> Vec<(&str, Option<Result<&Variable, &str>>)> {
        self.inspection
            .watches
            .iter()
            .map(|w| {
                let result = w
                    .token
                    .and_then(|t| {
                        self.session
                            .as_ref()
                            .filter(|s| s.state() == State::Stopped)?
                            .evaluation(t)
                    })
                    .map(|r| r.as_ref().map_err(String::as_str));
                (w.expression.as_str(), result)
            })
            .collect()
    }

    /// Valeur au survol, si elle est arrivée : document, position, étendue de l'expression, et
    /// texte (`x = 42`).
    pub fn hover_value(&self) -> Option<(DocumentId, usize, std::ops::Range<usize>, String)> {
        let hover = self.inspection.hover.as_ref()?;
        let result = self.session.as_ref()?.evaluation(hover.token)?;
        let Ok(value) = result else {
            return None;
        };
        let text = match &value.type_name {
            Some(t) => format!("{} = {} ({t})", hover.expression, value.value),
            None => format!("{} = {}", hover.expression, value.value),
        };
        Some((hover.document, hover.offset, hover.range.clone(), text))
    }
}

/// Expression sous la position `offset` : identifiant, avec les accès à un membre qui le
/// précèdent (`a.b.c`, `p->x`, `self.v`).
pub fn expression_at(
    buffer: &impl TextBuffer,
    offset: usize,
) -> Option<(std::ops::Range<usize>, String)> {
    let line = buffer.byte_to_line(offset).ok()?;
    let range = buffer.line_content_range(line).ok()?;
    let text = buffer.slice(range.clone()).ok()?;
    let at = offset.checked_sub(range.start)?;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    let index = bytes
        .iter()
        .position(|(i, c)| *i <= at && at < *i + c.len_utf8())?;
    if !word(bytes[index].1) {
        return None;
    }
    let mut end = index;
    while end + 1 < bytes.len() && word(bytes[end + 1].1) {
        end += 1;
    }
    let mut start = index;
    loop {
        while start > 0 && word(bytes[start - 1].1) {
            start -= 1;
        }
        // Accès à un membre : `.` ou `->` avant l'identifiant.
        let before = |n: usize| start.checked_sub(n).map(|i| bytes[i].1);
        let step = match (before(1), before(2)) {
            (Some('.'), _) => 1,
            (Some('>'), Some('-')) => 2,
            _ => 0,
        };
        if step == 0 || start < step + 1 || !word(bytes[start - step - 1].1) {
            break;
        }
        start -= step;
    }
    let first = bytes[start].0;
    let last = bytes[end].0 + bytes[end].1.len_utf8();
    let expression = text[first..last].to_owned();
    // Un nombre seul n'est pas une variable.
    if expression.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((range.start + first..range.start + last, expression))
}

impl Editor {
    /// Ajoute une expression surveillée (évaluée tout de suite si le programme est arrêté).
    pub fn debug_watch(&mut self, expression: &str) {
        let expression = expression.trim();
        if expression.is_empty()
            || self
                .debug
                .inspection
                .watches
                .iter()
                .any(|w| w.expression == expression)
        {
            return;
        }
        self.debug.inspection.watches.push(Watch {
            expression: expression.to_owned(),
            token: None,
        });
        self.evaluate_watches();
        self.debug.touch();
    }

    /// Retire l'expression surveillée numéro `index` (à partir de 0) ; renvoie si elle existait.
    pub fn debug_unwatch(&mut self, index: usize) -> bool {
        if index >= self.debug.inspection.watches.len() {
            return false;
        }
        self.debug.inspection.watches.remove(index);
        self.debug.touch();
        true
    }

    /// Expressions surveillées (pour la session).
    pub fn debug_watch_expressions(&self) -> Vec<String> {
        self.debug
            .inspection
            .watches
            .iter()
            .map(|w| w.expression.clone())
            .collect()
    }

    /// Remplace les expressions surveillées (session restaurée).
    pub(crate) fn restore_watches(&mut self, expressions: Vec<String>) {
        self.debug.inspection.watches.clear();
        for expression in expressions {
            self.debug_watch(&expression);
        }
    }

    /// Réévalue les expressions surveillées dans le cadre choisi.
    pub(crate) fn evaluate_watches(&mut self) {
        let Some(session) = self
            .debug
            .session
            .as_mut()
            .filter(|s| s.state() == State::Stopped && s.frame().is_some())
        else {
            return;
        };
        for watch in &mut self.debug.inspection.watches {
            watch.token = Some(session.evaluate(&watch.expression, "watch"));
        }
    }

    /// Évalue `expression` dans la console de débogage (le résultat y sera écrit).
    pub fn debug_evaluate(&mut self, expression: &str) -> Result<(), String> {
        let session = self
            .debug
            .session
            .as_mut()
            .filter(|s| s.state() != State::Terminated)
            .ok_or_else(|| "aucune session de débogage".to_owned())?;
        let token = session.evaluate(expression, "repl");
        self.debug.inspection.console.push(token);
        self.debug
            .print(ConsoleKind::Input, &format!("› {expression}"));
        Ok(())
    }

    /// Résultat d'une évaluation arrivé : écrit dans la console si elle vient de la console.
    pub(crate) fn evaluated(&mut self, token: u64) {
        let Some(index) = self
            .debug
            .inspection
            .console
            .iter()
            .position(|t| *t == token)
        else {
            return;
        };
        self.debug.inspection.console.remove(index);
        let result = self
            .debug
            .session
            .as_ref()
            .and_then(|s| s.evaluation(token))
            .cloned();
        match result {
            Some(Ok(value)) => self.debug.print(ConsoleKind::Result, &value.value),
            Some(Err(error)) => self.debug.print(ConsoleKind::Error, &error),
            None => {}
        }
    }

    /// Survol de la position `offset` du document `document` pendant une pause : l'expression
    /// qui s'y trouve est évaluée. Renvoie vrai si une évaluation est demandée.
    pub fn debug_hover(&mut self, document: DocumentId, offset: usize) -> bool {
        if self
            .debug
            .inspection
            .hover
            .as_ref()
            .is_some_and(|h| h.document == document && h.offset == offset)
        {
            return true;
        }
        self.debug.inspection.hover = None;
        let Some((range, expression)) = self
            .document(document)
            .and_then(|d| expression_at(d.buffer(), offset))
        else {
            return false;
        };
        let Some(session) = self
            .debug
            .session
            .as_mut()
            .filter(|s| s.state() == State::Stopped && s.frame().is_some())
        else {
            return false;
        };
        let context = if session.supports("supportsEvaluateForHovers") {
            "hover"
        } else {
            "watch"
        };
        let token = session.evaluate(&expression, context);
        self.debug.inspection.hover = Some(HoverEvaluation {
            document,
            offset,
            range,
            expression,
            token,
        });
        true
    }

    /// Oublie la valeur au survol.
    pub fn clear_debug_hover(&mut self) {
        self.debug.inspection.hover = None;
    }

    /// Déplie ou replie le nœud `path` de l'arbre des variables.
    pub fn debug_toggle_variable(&mut self, path: &str) {
        let toggled = &mut self.debug.inspection.toggled;
        if !toggled.remove(path) {
            toggled.insert(path.to_owned());
        }
        self.debug.touch();
    }

    /// Arbre des variables du cadre choisi, tel qu'il est déplié. Les enfants d'un nœud
    /// déplié qui ne sont pas encore là sont demandés.
    pub fn debug_variable_tree(&mut self) -> Vec<VariableRow> {
        let mut rows = Vec::new();
        let mut wanted = Vec::new();
        let toggled = &self.debug.inspection.toggled;
        let Some(session) = self
            .debug
            .session
            .as_ref()
            .filter(|s| s.state() == State::Stopped)
        else {
            return rows;
        };
        for scope in session.scopes() {
            let path = scope.name.clone();
            // Déplié par défaut sauf si coûteux ; basculé par l'utilisateur.
            let open = scope.expensive == toggled.contains(&path);
            let children = session.variables(scope.reference);
            rows.push(VariableRow {
                depth: 0,
                name: scope.name.clone(),
                value: String::new(),
                type_name: None,
                path: path.clone(),
                expandable: scope.reference > 0,
                open,
                loading: open && children.is_none(),
            });
            if open {
                match children {
                    Some(children) => {
                        push_children(session, toggled, children, &path, 1, &mut rows, &mut wanted);
                    }
                    None => wanted.push(scope.reference),
                }
            }
        }
        if let Some(session) = self.debug.session.as_mut() {
            for reference in wanted {
                session.expand(reference);
            }
        }
        rows
    }
}

/// Ajoute les variables `children` (et leurs enfants dépliés) sous le nœud `parent`.
fn push_children(
    session: &cupride_dap::Session,
    toggled: &BTreeSet<String>,
    children: &[Variable],
    parent: &str,
    depth: u32,
    rows: &mut Vec<VariableRow>,
    wanted: &mut Vec<i64>,
) {
    for variable in children {
        let path = format!("{parent}/{}", variable.name);
        let expandable = variable.reference > 0;
        let open = expandable && toggled.contains(&path) && depth < MAX_DEPTH;
        let grandchildren = open
            .then(|| session.variables(variable.reference))
            .flatten();
        rows.push(VariableRow {
            depth,
            name: variable.name.clone(),
            value: variable.value.clone(),
            type_name: variable.type_name.clone(),
            path: path.clone(),
            expandable,
            open,
            loading: open && grandchildren.is_none(),
        });
        if open {
            match grandchildren {
                Some(list) => push_children(session, toggled, list, &path, depth + 1, rows, wanted),
                None => wanted.push(variable.reference),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use cupride_text::Rope;

    use super::*;

    #[test]
    fn expression_sous_la_souris() {
        let text = Rope::from("  total = self.items.len() + p->x + 42;\n");
        let at = |s: &str| text.to_string().find(s).unwrap();
        let get = |offset: usize| expression_at(&text, offset).map(|(_, e)| e);
        assert_eq!(get(at("total") + 2).as_deref(), Some("total"));
        assert_eq!(get(at("items") + 1).as_deref(), Some("self.items"));
        assert_eq!(get(at("len")).as_deref(), Some("self.items.len"));
        assert_eq!(get(at("x +")).as_deref(), Some("p->x"));
        assert_eq!(get(at("42")), None, "nombre");
        assert_eq!(get(at("=")), None, "opérateur");
        let (range, _) = expression_at(&text, at("items")).unwrap();
        assert_eq!(&text.to_string()[range], "self.items");
    }
}
