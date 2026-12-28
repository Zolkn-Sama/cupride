//! Infobulle au survol du texte : diagnostics sous la souris, et informations du serveur de
//! langage (type, documentation) après un court arrêt de la souris ou avec `lsp hover`.

use std::time::{Duration, Instant};

use cupride_core::DocumentId;
use cupride_core::layout::PanelId;
use cupride_render::Rect;
use cupride_ui::{Pointer, Tooltip, TooltipLine, markdown_lines, severity_color};

use super::App;

/// Arrêt de la souris au-delà duquel le serveur de langage est interrogé.
pub(super) const HOVER_DELAY: Duration = Duration::from_millis(500);

/// Ce que montre l'infobulle, pour ne la refaire que si ça change.
pub(super) type HoverKey = Vec<String>;

impl App {
    /// Texte sous le point (`x`, `y`) : panneau, document, position.
    fn text_under(&self, x: f32, y: f32) -> Option<(PanelId, DocumentId, usize)> {
        let state = self.windows.get(&self.current)?;
        let panel = state.views.panel_at(x, y)?;
        let view = state.editor_view(Some(panel))?;
        if view.pointer_at(x, y) != Pointer::Text {
            return None;
        }
        let id = self.editor.panel_document(panel)?;
        let document = self.editor.document(id)?;
        Some((panel, id, view.offset_at(x, y, document.buffer())))
    }

    /// La souris a bougé en (`x`, `y`) : l'infobulle suit ce qu'elle survole, et le serveur sera
    /// interrogé si elle s'arrête.
    pub(super) fn update_hover(&mut self, x: f32, y: f32) {
        let target = self.text_under(x, y).map(|(_, id, offset)| (id, offset));
        let waiting = self.hover_wait.map(|(t, _)| t);
        if target != waiting && target != self.hover_requested {
            self.hover_wait = target.map(|t| (t, Instant::now() + HOVER_DELAY));
            self.hover_requested = None;
            if self.editor.hover().is_some_and(|h| h.from_mouse) {
                self.editor.clear_hover();
            }
        }
        self.refresh_tooltip();
    }

    /// La souris s'est arrêtée assez longtemps : le serveur est interrogé.
    pub(super) fn hover_due(&mut self, now: Instant) {
        let Some(((id, offset), deadline)) = self.hover_wait else {
            return;
        };
        if now < deadline {
            return;
        }
        self.hover_wait = None;
        self.hover_requested = Some((id, offset));
        self.editor.request_hover(id, offset, true);
        // Programme débogué arrêté : la valeur de l'expression survolée.
        self.editor.debug_hover(id, offset);
    }

    /// Retire l'infobulle (frappe, clic).
    pub(super) fn hide_hover(&mut self) {
        self.hover_wait = None;
        self.hover_requested = None;
        if self.editor.hover().is_some() {
            self.editor.clear_hover();
        }
        self.editor.clear_debug_hover();
        if self.tooltip.take().is_some() {
            self.hover_key = None;
            self.request_redraw();
        }
    }

    /// Refait l'infobulle : diagnostics sous la souris, informations du serveur (sous la souris,
    /// ou au curseur après `lsp hover`).
    pub(super) fn refresh_tooltip(&mut self) {
        let (x, y) = self.mouse_position;
        let mut lines = Vec::new();
        let mut anchor = None;
        if let Some((panel, id, offset)) = self.text_under(x, y) {
            // Valeur de l'expression survolée, pendant une pause du programme débogué.
            if let Some((_, _, range, text)) =
                self.editor
                    .debugger()
                    .hover_value()
                    .filter(|(document, at, ..)| {
                        *document == id && self.hover_requested == Some((id, *at))
                    })
            {
                lines.push(TooltipLine::colored(text, self.theme.warning));
                anchor = self.offset_rect(panel, id, range.start);
            }
            if let Some((diagnostic_lines, at)) = self.diagnostics_at(panel, id, offset) {
                if !lines.is_empty() {
                    lines.push(TooltipLine::colored("─".repeat(32), self.theme.border));
                }
                lines.extend(diagnostic_lines);
                anchor = anchor.or(Some(at));
            }
            if let Some(hover) = self
                .editor
                .hover()
                .filter(|h| h.from_mouse && h.document == id)
                .filter(|_| self.hover_requested == Some((id, offset)))
            {
                if !lines.is_empty() {
                    lines.push(TooltipLine::colored("─".repeat(32), self.theme.border));
                }
                lines.extend(markdown_lines(&hover.markdown, &self.theme));
                anchor = anchor.or_else(|| self.offset_rect(panel, id, hover.offset));
            }
        }
        // Survol demandé au clavier : au curseur.
        if lines.is_empty()
            && let Some(hover) = self.editor.hover().filter(|h| !h.from_mouse)
            && let Some(panel) = self.editor.active_panel()
            && let Some(at) = self.offset_rect(panel, hover.document, hover.offset)
        {
            lines = markdown_lines(&hover.markdown, &self.theme);
            anchor = Some(at);
        }
        let key: HoverKey = lines.iter().map(|l| l.text.clone()).collect();
        let key = (!key.is_empty()).then_some(key);
        if key == self.hover_key {
            return;
        }
        self.hover_key = key;
        self.tooltip = anchor
            .filter(|_| !lines.is_empty())
            .map(|anchor| Tooltip::new(lines, anchor));
        self.request_redraw();
    }

    /// Rectangle de la position `offset` du document `id` dans le panneau `panel`.
    fn offset_rect(&self, panel: PanelId, id: DocumentId, offset: usize) -> Option<Rect> {
        let state = self.windows.get(&self.current)?;
        let view = state.editor_view(Some(panel))?;
        let document = self.editor.document(id)?;
        view.offset_rect(document.buffer(), offset)
    }

    /// Diagnostics à la position `offset` : leurs lignes, et où placer l'infobulle.
    fn diagnostics_at(
        &self,
        panel: PanelId,
        id: DocumentId,
        offset: usize,
    ) -> Option<(Vec<TooltipLine>, Rect)> {
        let document = self.editor.document(id)?;
        let buffer = document.buffer();
        let diagnostics = self.editor.diagnostics().for_path(document.path()?);
        let mut start = None;
        let mut lines = Vec::new();
        for diagnostic in diagnostics {
            let Some(range) = diagnostic.byte_range(buffer) else {
                continue;
            };
            let end = range.end.max(range.start + 1);
            if !(range.start <= offset && offset < end) {
                continue;
            }
            start = Some(start.map_or(range.start, |s: usize| s.min(range.start)));
            lines.push(TooltipLine::colored(
                diagnostic.label(),
                severity_color(&self.theme, diagnostic.severity),
            ));
            lines.extend(diagnostic.message.lines().skip(1).map(TooltipLine::plain));
        }
        let anchor = self.offset_rect(panel, id, start?)?;
        Some((lines, anchor))
    }
}
