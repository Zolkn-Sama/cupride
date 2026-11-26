//! Infobulle au survol du texte : diagnostics sous la souris.

use cupride_core::layout::PanelId;
use cupride_render::Rect;
use cupride_ui::{Pointer, Tooltip, TooltipLine, severity_color};

use super::App;

/// Ce que montre l'infobulle, pour ne la refaire que si ça change.
pub(super) type HoverKey = (PanelId, Vec<String>);

impl App {
    /// La souris a bougé en (`x`, `y`) : l'infobulle suit ce qu'elle survole.
    pub(super) fn update_hover(&mut self, x: f32, y: f32) {
        let found = self.hover_at(x, y);
        let key = found.as_ref().map(|(key, _, _)| key.clone());
        if key == self.hover_key {
            return;
        }
        self.hover_key = key;
        self.tooltip = found.map(|(_, lines, anchor)| Tooltip::new(lines, anchor));
        self.request_redraw();
    }

    /// Retire l'infobulle (frappe, clic).
    pub(super) fn hide_hover(&mut self) {
        if self.tooltip.take().is_some() {
            self.hover_key = None;
            self.request_redraw();
        }
    }

    /// Diagnostics sous le point (`x`, `y`) : de quoi faire l'infobulle, et où la placer.
    fn hover_at(&self, x: f32, y: f32) -> Option<(HoverKey, Vec<TooltipLine>, Rect)> {
        let state = self.windows.get(&self.current)?;
        let panel = state.views.panel_at(x, y)?;
        let view = state.editor_view(Some(panel))?;
        if view.pointer_at(x, y) != Pointer::Text {
            return None;
        }
        let document = self
            .editor
            .panel_document(panel)
            .and_then(|id| self.editor.document(id))?;
        let buffer = document.buffer();
        let offset = view.offset_at(x, y, buffer);
        let diagnostics = self.editor.diagnostics().for_path(document.path()?);
        let mut start = None;
        let mut lines = Vec::new();
        let mut labels = Vec::new();
        for diagnostic in diagnostics {
            let Some(range) = diagnostic.byte_range(buffer) else {
                continue;
            };
            let end = range.end.max(range.start + 1);
            if !(range.start <= offset && offset < end) {
                continue;
            }
            start = Some(start.map_or(range.start, |s: usize| s.min(range.start)));
            let label = diagnostic.label();
            lines.push(TooltipLine {
                text: label.clone(),
                color: Some(severity_color(&self.theme, diagnostic.severity)),
            });
            lines.extend(diagnostic.message.lines().skip(1).map(TooltipLine::plain));
            labels.push(label);
        }
        let anchor = view.offset_rect(buffer, start?)?;
        Some(((panel, labels), lines, anchor))
    }
}
