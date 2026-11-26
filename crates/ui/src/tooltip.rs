//! Infobulle : quelques lignes de texte dans un cadre, sous (ou au-dessus d') un point du texte.
//! Sert aux diagnostics survolés et aux informations des serveurs de langage.

use cupride_render::{Color, Layer, Quad, Rect, TextSystem};

use crate::label::Label;
use crate::style::Style;
use crate::theme::Theme;

/// Lignes au plus.
const MAX_LINES: usize = 24;
/// Caractères au plus par ligne, avant de la couper.
const MAX_CHARS: usize = 90;

/// Une ligne d'infobulle, avec sa couleur (celle du texte sinon), et des plages colorées
/// (code coloré, code en ligne).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TooltipLine {
    pub text: String,
    pub color: Option<Color>,
    /// Plages colorées, en octets, triées. Une ligne qui en a n'est pas coupée.
    pub spans: Vec<(std::ops::Range<usize>, Color)>,
}

impl TooltipLine {
    /// Ligne de la couleur du texte.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Ligne d'une couleur.
    pub fn colored(text: impl Into<String>, color: Color) -> Self {
        Self {
            text: text.into(),
            color: Some(color),
            spans: Vec::new(),
        }
    }
}

/// Coupe `text` en lignes de [`MAX_CHARS`] caractères au plus, aux espaces si possible.
fn wrap(text: &str) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut current = String::new();
        for word in paragraph.split(' ') {
            let width = current.chars().count() + word.chars().count() + 1;
            if !current.is_empty() && width > MAX_CHARS {
                lines.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
            // Un mot plus long que la ligne : coupé.
            while current.chars().count() > MAX_CHARS {
                let cut = current
                    .char_indices()
                    .nth(MAX_CHARS)
                    .map_or(current.len(), |(i, _)| i);
                let rest = current.split_off(cut);
                lines.push(std::mem::replace(&mut current, rest));
            }
        }
        lines.push(current);
    }
    lines
}

/// Infobulle à afficher près d'un endroit du texte (`anchor`).
#[derive(Debug, Default)]
pub struct Tooltip {
    lines: Vec<TooltipLine>,
    labels: Vec<Label>,
    anchor: Rect,
    area: Rect,
}

impl Tooltip {
    /// Infobulle de ces lignes (coupées si trop longues), près du rectangle `anchor`.
    pub fn new(lines: Vec<TooltipLine>, anchor: Rect) -> Self {
        let mut wrapped: Vec<TooltipLine> = lines
            .into_iter()
            .flat_map(|line| {
                if !line.spans.is_empty() {
                    return vec![line];
                }
                let color = line.color;
                wrap(&line.text)
                    .into_iter()
                    .map(|text| TooltipLine {
                        text,
                        color,
                        spans: Vec::new(),
                    })
                    .collect()
            })
            .collect();
        if wrapped.len() > MAX_LINES {
            wrapped.truncate(MAX_LINES);
            wrapped.push(TooltipLine::plain("…"));
        }
        Self {
            lines: wrapped,
            labels: Vec::new(),
            anchor,
            area: Rect::default(),
        }
    }

    /// Lignes affichées.
    pub fn lines(&self) -> &[TooltipLine] {
        &self.lines
    }

    /// Zone occupée, après [`Tooltip::prepare`].
    pub fn area(&self) -> Rect {
        self.area
    }

    /// Met en forme et place l'infobulle : sous l'ancre si elle y tient, sinon au-dessus, et
    /// dans `window`.
    pub fn prepare(&mut self, text: &mut TextSystem, style: &Style, window: Rect) {
        self.labels.resize_with(self.lines.len(), Label::default);
        for (label, line) in self.labels.iter_mut().zip(&self.lines) {
            label.set_spans(
                text,
                &line.text,
                &line.spans,
                &style.family,
                style.metrics(),
            );
        }
        let padding = style.px(8.0);
        let width = self.labels.iter().map(Label::width).fold(0.0, f32::max) + 2.0 * padding;
        let width = width.min(window.width);
        let height = self.lines.len() as f32 * style.line_height + 2.0 * padding;
        let below = self.anchor.bottom() + style.px(2.0);
        let y = if below + height <= window.bottom() {
            below
        } else {
            (self.anchor.y - height - style.px(2.0)).max(window.y)
        };
        let x = self.anchor.x.min(window.right() - width).max(window.x);
        self.area = Rect::new(x.round(), y.round(), width.round(), height.round());
    }

    /// Place l'infobulle (déjà préparée) avec son coin haut gauche en (`x`, `y`).
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.area.x = x.round();
        self.area.y = y.round();
    }

    /// Dessine l'infobulle dans `layer`.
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
        for (index, (label, line)) in self.labels.iter().zip(&self.lines).enumerate() {
            layer.texts.extend(label.item(
                a.x + padding,
                a.y + padding + index as f32 * style.line_height,
                a,
                line.color.unwrap_or(theme.foreground),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lignes_coupees() {
        let long = "mot ".repeat(40);
        let lines = wrap(&format!("court\n{long}"));
        assert_eq!(lines[0], "court");
        assert_eq!(wrap(""), [""], "ligne vide gardée");
        assert!(lines.len() > 2);
        assert!(lines.iter().all(|l| l.chars().count() <= MAX_CHARS));
        let word = "x".repeat(200);
        assert_eq!(wrap(&word).len(), 3, "mot trop long coupé");
    }

    #[test]
    fn place_sous_ou_au_dessus() {
        let mut text = TextSystem::new();
        let style = crate::editor_view::ViewSettings::default().style(1.0);
        let window = Rect::new(0.0, 0.0, 400.0, 300.0);
        let mut tooltip = Tooltip::new(
            vec![TooltipLine::plain("erreur : x")],
            Rect::new(10.0, 20.0, 2.0, 18.0),
        );
        tooltip.prepare(&mut text, &style, window);
        assert!(
            tooltip.area().y >= 38.0,
            "sous l'ancre : {:?}",
            tooltip.area()
        );
        let mut low = Tooltip::new(
            vec![TooltipLine::plain("x"); 3],
            Rect::new(390.0, 280.0, 2.0, 18.0),
        );
        low.prepare(&mut text, &style, window);
        assert!(low.area().bottom() <= 280.0, "au-dessus : {:?}", low.area());
        assert!(low.area().right() <= 400.0, "dans la fenêtre");
    }
}
