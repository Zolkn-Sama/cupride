//! Fenêtre des propositions de complétion, sous le mot complété : libellé et genre de chaque
//! proposition, la choisie en surbrillance, et sa documentation à côté.

use cupride_core::completion::Completion;
use cupride_render::{Layer, Quad, Rect, TextSystem};

use crate::label::Label;
use crate::style::Style;
use crate::theme::Theme;
use crate::tooltip::{Tooltip, TooltipLine};

/// Propositions visibles à la fois.
pub(crate) const VISIBLE_ROWS: usize = 10;

/// Fenêtre des propositions.
#[derive(Debug, Default)]
pub struct CompletionPopup {
    rows: Vec<(Label, Label)>,
    /// Rang (parmi les propositions affichées) de la première ligne visible.
    top: usize,
    selected: usize,
    count: usize,
    area: Rect,
    documentation: Option<Tooltip>,
}

impl CompletionPopup {
    /// Zone occupée par la liste.
    pub fn area(&self) -> Rect {
        self.area
    }

    fn row_height(style: &Style) -> f32 {
        style.line_height + style.px(2.0)
    }

    /// Met en forme les propositions de `completion`, sous (ou au-dessus de) `anchor` (le début
    /// du mot), dans `window`.
    pub fn prepare(
        &mut self,
        text: &mut TextSystem,
        style: &Style,
        completion: &Completion,
        anchor: Rect,
        window: Rect,
    ) {
        let shown: Vec<_> = completion.shown().collect();
        self.count = shown.len();
        self.selected = completion.selected();
        // La proposition choisie reste visible.
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + VISIBLE_ROWS {
            self.top = self.selected + 1 - VISIBLE_ROWS;
        }
        self.top = self.top.min(self.count.saturating_sub(VISIBLE_ROWS));
        let visible = &shown[self.top..(self.top + VISIBLE_ROWS).min(self.count)];
        self.rows.resize_with(visible.len(), Default::default);
        for ((label, kind), item) in self.rows.iter_mut().zip(visible) {
            let text_label = match &item.label_detail {
                Some(detail) if !item.label.contains(detail.as_str()) => {
                    format!("{}{detail}", item.label)
                }
                _ => item.label.clone(),
            };
            label.set(text, &text_label, &style.family, style.metrics());
            kind.set(
                text,
                item.kind.unwrap_or_default(),
                &style.family,
                style.metrics(),
            );
        }
        let padding = style.px(8.0);
        let gap = style.px(16.0);
        let width = self
            .rows
            .iter()
            .map(|(l, k)| l.width() + gap + k.width())
            .fold(style.px(160.0), f32::max)
            + 2.0 * padding;
        let width = width.min(window.width * 0.6);
        let height = self.rows.len() as f32 * Self::row_height(style) + 2.0 * style.px(4.0);
        let below = anchor.bottom() + style.px(2.0);
        let y = if below + height <= window.bottom() {
            below
        } else {
            (anchor.y - height - style.px(2.0)).max(window.y)
        };
        let x = anchor.x.min(window.right() - width).max(window.x);
        self.area = Rect::new(x.round(), y.round(), width.round(), height.round());
        // Documentation de la proposition choisie, à droite de la liste.
        self.documentation = completion.selected_item().and_then(|item| {
            let mut lines = Vec::new();
            if let Some(detail) = &item.detail {
                lines.push(TooltipLine {
                    text: detail.clone(),
                    color: None,
                    spans: Vec::new(),
                });
            }
            if let Some(documentation) = &item.documentation {
                if !lines.is_empty() {
                    lines.push(TooltipLine::plain(""));
                }
                lines.extend(documentation.lines().map(TooltipLine::plain));
            }
            if lines.is_empty() {
                return None;
            }
            let mut tooltip = Tooltip::new(lines, self.area);
            tooltip.prepare(text, style, window);
            // À droite de la liste, sinon à gauche, sinon dessous.
            let gap = style.px(4.0);
            let width = tooltip.area().width;
            let (x, y) = if self.area.right() + gap + width <= window.right() {
                (self.area.right() + gap, self.area.y)
            } else if self.area.x - gap - width >= window.x {
                (self.area.x - gap - width, self.area.y)
            } else {
                (
                    self.area.x.min(window.right() - width).max(window.x),
                    self.area.bottom() + gap,
                )
            };
            tooltip.move_to(x, y);
            Some(tooltip)
        });
    }

    /// Rang (parmi les propositions affichées) de la ligne sous le point (`x`, `y`).
    pub fn item_at(&self, x: f32, y: f32, style: &Style) -> Option<usize> {
        if !self.area.contains(x, y) {
            return None;
        }
        let row = ((y - self.area.y - style.px(4.0)) / Self::row_height(style)).floor();
        let index = self.top + row.max(0.0) as usize;
        (index < self.count).then_some(index)
    }

    /// Dessine la fenêtre dans `layer`.
    pub fn draw<'a>(&'a self, layer: &mut Layer<'a>, style: &Style, theme: &Theme) {
        let border = style.px(1.0).max(1.0);
        let a = self.area;
        layer.quads.push(Quad::new(a, theme.border));
        layer.quads.push(Quad::new(
            Rect::new(
                a.x + border,
                a.y + border,
                a.width - 2.0 * border,
                a.height - 2.0 * border,
            ),
            theme.popup,
        ));
        let padding = style.px(8.0);
        let height = Self::row_height(style);
        for (row, (label, kind)) in self.rows.iter().enumerate() {
            let top = a.y + style.px(4.0) + row as f32 * height;
            if self.top + row == self.selected {
                layer.quads.push(Quad::new(
                    Rect::new(a.x + border, top, a.width - 2.0 * border, height),
                    theme.list_selection,
                ));
            }
            let text_top = top + style.px(1.0);
            layer
                .texts
                .extend(label.item(a.x + padding, text_top, a, theme.foreground));
            layer.texts.extend(kind.item(
                a.right() - padding - kind.width(),
                text_top,
                a,
                theme.muted,
            ));
        }
        if let Some(documentation) = &self.documentation {
            documentation.draw(layer, style, theme);
        }
    }
}
