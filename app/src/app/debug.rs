//! Panneaux du débogueur : pile d'appels, variables dépliables, expressions surveillées,
//! console. Ce sont des panneaux de lignes (comme ceux des plugins), remplis par l'application
//! depuis l'état du débogueur du noyau.

use std::time::Instant;

use cupride_core::debug::{
    ConsoleKind, PANEL_CONSOLE, PANEL_PREFIX, PANEL_STACK, PANEL_VARIABLES, PANEL_WATCH,
    SessionState as State,
};
use cupride_core::layout::PanelId;
use cupride_ui::{PanelColor, PanelLine, PanelSpan};

use super::App;

/// Lignes de la console montrées.
const CONSOLE_LINES: usize = 1_000;

/// Types des panneaux du débogueur et leur titre.
const PANELS: [(&str, &str); 4] = [
    (PANEL_STACK, "Pile d'appels"),
    (PANEL_VARIABLES, "Variables"),
    (PANEL_WATCH, "Surveillance"),
    (PANEL_CONSOLE, "Console de débogage"),
];

fn span(text: impl Into<String>, color: Option<PanelColor>, bold: bool) -> PanelSpan {
    PanelSpan {
        text: text.into(),
        color,
        bold,
        italic: false,
    }
}

fn line(spans: Vec<PanelSpan>, value: Option<String>, indent: u32) -> PanelLine {
    PanelLine {
        spans,
        value,
        indent,
    }
}

fn muted(text: impl Into<String>) -> PanelLine {
    line(vec![span(text, Some(PanelColor::Muted), false)], None, 0)
}

impl App {
    /// Déclare les types des panneaux du débogueur (titres, touches).
    pub(super) fn register_debug_panels(&mut self) {
        let mut panels = self.plugin_panels.borrow_mut();
        for (kind, title) in PANELS {
            panels.set_kind_title(kind, title);
        }
        panels.set_kind_keys(
            PANEL_WATCH,
            vec!["delete".to_owned(), "backspace".to_owned()],
        );
    }

    /// Remplit les panneaux du débogueur ouverts, si l'état a changé (ou `force`). Renvoie vrai
    /// s'il faut redessiner.
    pub(super) fn refresh_debug_panels(&mut self, force: bool) -> bool {
        let panels: Vec<(PanelId, String)> = self
            .editor
            .workspace()
            .panels()
            .filter(|p| p.kind().as_str().starts_with(PANEL_PREFIX))
            .map(|p| (p.id(), p.kind().as_str().to_owned()))
            .collect();
        let key = (
            self.editor.debugger().generation(),
            panels.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
        );
        if !force && self.debug_panels_shown.as_ref() == Some(&key) {
            return false;
        }
        for (panel, kind) in &panels {
            let lines = match kind.as_str() {
                PANEL_STACK => self.stack_lines(),
                PANEL_VARIABLES => self.variable_lines(),
                PANEL_WATCH => self.watch_lines(),
                PANEL_CONSOLE => self.console_lines(),
                _ => continue,
            };
            self.plugin_panels.borrow_mut().set_content(*panel, lines);
        }
        // Les variables dépliées demandent leurs enfants : la génération a pu changer.
        let key = (self.editor.debugger().generation(), key.1);
        self.debug_panels_shown = Some(key);
        !panels.is_empty()
    }

    fn stack_lines(&self) -> Vec<PanelLine> {
        let Some(session) = self.editor.debugger().session() else {
            return vec![muted("Aucune session — debug start (F5)")];
        };
        match session.state() {
            State::Starting => return vec![muted("Démarrage…")],
            State::Running => return vec![muted("Le programme tourne — debug pause (F6)")],
            State::Terminated => return vec![muted("Session terminée")],
            State::Stopped => {}
        }
        let mut lines = Vec::new();
        if let Some(stop) = session.stop() {
            let thread = stop
                .thread
                .and_then(|id| session.threads().iter().find(|t| t.id == id))
                .map(|t| format!(" — {}", t.name))
                .unwrap_or_default();
            lines.push(line(
                vec![span(
                    format!("⏸ {}{thread}", stop.reason),
                    Some(PanelColor::Warning),
                    true,
                )],
                None,
                0,
            ));
        }
        let selected = session.frame().map(|f| f.id);
        for frame in session.frames() {
            let place = match (&frame.path, &frame.source) {
                (Some(path), _) => format!(
                    "  {}:{}",
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    frame.line
                ),
                (None, Some(source)) => format!("  {source}"),
                (None, None) => String::new(),
            };
            let current = selected == Some(frame.id);
            lines.push(line(
                vec![
                    span(
                        if current { "▶ " } else { "  " },
                        Some(PanelColor::Accent),
                        false,
                    ),
                    span(
                        frame.name.clone(),
                        current.then_some(PanelColor::Accent),
                        current,
                    ),
                    span(place, Some(PanelColor::Muted), false),
                ],
                Some(format!("frame:{}", frame.id)),
                0,
            ));
        }
        if lines.len() <= 1 && session.frames().is_empty() {
            lines.push(muted("…"));
        }
        lines
    }

    fn variable_lines(&mut self) -> Vec<PanelLine> {
        let rows = self.editor.debug_variable_tree();
        if rows.is_empty() {
            return vec![muted("Variables visibles à l'arrêt du programme")];
        }
        rows.into_iter()
            .map(|row| {
                let arrow = match (row.expandable, row.open) {
                    (true, true) => "▾ ",
                    (true, false) => "▸ ",
                    _ => "  ",
                };
                let mut spans = vec![
                    span(arrow, Some(PanelColor::Muted), false),
                    span(
                        row.name,
                        (row.depth > 0).then_some(PanelColor::Accent),
                        row.depth == 0,
                    ),
                ];
                if row.depth > 0 {
                    spans.push(span(" = ", Some(PanelColor::Muted), false));
                    spans.push(span(row.value, None, false));
                }
                if let Some(type_name) = row.type_name {
                    spans.push(span(
                        format!("  {type_name}"),
                        Some(PanelColor::Muted),
                        false,
                    ));
                }
                if row.loading {
                    spans.push(span(" …", Some(PanelColor::Muted), false));
                }
                let value = row.expandable.then(|| format!("var:{}", row.path));
                line(spans, value, row.depth)
            })
            .collect()
    }

    fn watch_lines(&self) -> Vec<PanelLine> {
        let mut lines: Vec<PanelLine> = self
            .editor
            .debugger()
            .watches()
            .into_iter()
            .enumerate()
            .map(|(i, (expression, result))| {
                let mut spans = vec![span(expression, Some(PanelColor::Accent), false)];
                match result {
                    Some(Ok(value)) => {
                        spans.push(span(" = ", Some(PanelColor::Muted), false));
                        spans.push(span(value.value.clone(), None, false));
                    }
                    Some(Err(error)) => {
                        spans.push(span(format!("  {error}"), Some(PanelColor::Error), false));
                    }
                    None => spans.push(span("  —", Some(PanelColor::Muted), false)),
                }
                line(spans, Some(format!("watch:{i}")), 0)
            })
            .collect();
        lines.push(line(
            vec![span(
                "+ Surveiller une expression…",
                Some(PanelColor::Muted),
                false,
            )],
            Some("add".to_owned()),
            0,
        ));
        lines
    }

    fn console_lines(&self) -> Vec<PanelLine> {
        let console = self.editor.debugger().console();
        let start = console.len().saturating_sub(CONSOLE_LINES);
        let mut lines: Vec<PanelLine> = console[start..]
            .iter()
            .map(|l| {
                let color = match &l.kind {
                    ConsoleKind::Output(category) if category == "stderr" => {
                        Some(PanelColor::Error)
                    }
                    ConsoleKind::Output(category) if category == "stdout" => None,
                    ConsoleKind::Output(category) if category == "important" => {
                        Some(PanelColor::Warning)
                    }
                    ConsoleKind::Output(_) | ConsoleKind::Info => Some(PanelColor::Muted),
                    ConsoleKind::Input => Some(PanelColor::Accent),
                    ConsoleKind::Result => None,
                    ConsoleKind::Error => Some(PanelColor::Error),
                };
                line(vec![span(l.text.clone(), color, false)], None, 0)
            })
            .collect();
        lines.push(line(
            vec![span(
                "› Évaluer une expression…",
                Some(PanelColor::Muted),
                false,
            )],
            Some("eval".to_owned()),
            0,
        ));
        lines
    }

    /// Ligne choisie dans un panneau du débogueur.
    pub(super) fn debug_panel_activated(&mut self, value: &str) {
        let (action, argument) = value.split_once(':').unwrap_or((value, ""));
        match action {
            "frame" => {
                if let Ok(id) = argument.parse() {
                    self.editor.debug_select_frame(id);
                    self.after_any_command(Instant::now());
                }
            }
            "var" => self.editor.debug_toggle_variable(argument),
            "add" => self.open_command_line("debug watch "),
            "eval" => self.open_command_line("debug eval "),
            "watch" => {
                // Réévaluer dans la console, pour voir le détail.
                if let Some(expression) = argument
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.editor.debug_watch_expressions().get(i).cloned())
                {
                    self.open_command_line(&format!("debug eval {expression}"));
                }
            }
            _ => {}
        }
        self.refresh_debug_panels(true);
        self.request_redraw();
    }

    /// Touche dans un panneau du débogueur : Suppr retire l'expression surveillée choisie.
    pub(super) fn debug_panel_key(&mut self, key: &str, value: Option<&str>) {
        if (key == "delete" || key == "backspace")
            && let Some(index) = value
                .and_then(|v| v.strip_prefix("watch:"))
                .and_then(|i| i.parse().ok())
        {
            self.editor.debug_unwatch(index);
            self.refresh_debug_panels(true);
            self.request_redraw();
        }
    }
}
