//! Texte d'interface : une ligne mise en forme, refaite seulement quand elle change.

use cupride_render::text::{Attrs, Buffer, Family, Metrics, Shaping, Wrap};
use cupride_render::{Color, Rect, TextItem, TextSystem};

/// Une ligne de texte mise en forme.
pub struct Label {
    text: String,
    /// Plages colorées (en octets) et leur couleur.
    spans: Vec<(std::ops::Range<usize>, Color)>,
    italic: bool,
    family: String,
    metrics: Metrics,
    buffer: Option<Buffer>,
    width: f32,
}

impl std::fmt::Debug for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Label")
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

impl Default for Label {
    fn default() -> Self {
        Self {
            text: String::new(),
            spans: Vec::new(),
            italic: false,
            family: String::new(),
            metrics: Metrics::new(1.0, 1.0),
            buffer: None,
            width: 0.0,
        }
    }
}

/// Attributs de police pour la famille `family` (`monospace` ou un nom).
pub(crate) fn attrs(family: &str) -> Attrs<'_> {
    let family = if family.eq_ignore_ascii_case("monospace") {
        Family::Monospace
    } else {
        Family::Name(family)
    };
    Attrs::new().family(family)
}

impl Label {
    /// Met `text` en forme, si lui, la police ou la taille ont changé.
    pub fn set(
        &mut self,
        text_system: &mut TextSystem,
        text: &str,
        family: &str,
        metrics: Metrics,
    ) {
        self.set_highlighted(text_system, text, &[], Color::default(), family, metrics);
    }

    /// Comme [`Label::set`], en italique si `italic`.
    pub fn set_italic(
        &mut self,
        text_system: &mut TextSystem,
        text: &str,
        italic: bool,
        family: &str,
        metrics: Metrics,
    ) {
        if self.italic != italic {
            self.italic = italic;
            self.buffer = None;
        }
        self.set_highlighted(text_system, text, &[], Color::default(), family, metrics);
    }

    /// Met `text` en forme, les caractères aux positions `highlights` (en octets) de la couleur
    /// `color` ; les autres prennent la couleur donnée au dessin.
    pub fn set_highlighted(
        &mut self,
        text_system: &mut TextSystem,
        text: &str,
        highlights: &[usize],
        color: Color,
        family: &str,
        metrics: Metrics,
    ) {
        let spans: Vec<(std::ops::Range<usize>, Color)> = text
            .char_indices()
            .filter(|(i, _)| highlights.contains(i))
            .map(|(i, c)| (i..i + c.len_utf8(), color))
            .collect();
        self.set_spans(text_system, text, &spans, family, metrics);
    }

    /// Met `text` en forme, les plages `spans` (en octets, triées, sans chevauchement) de leur
    /// couleur ; le reste prend la couleur donnée au dessin.
    pub fn set_spans(
        &mut self,
        text_system: &mut TextSystem,
        text: &str,
        spans: &[(std::ops::Range<usize>, Color)],
        family: &str,
        metrics: Metrics,
    ) {
        if self.buffer.is_some()
            && self.text == text
            && self.spans == spans
            && self.family == family
            && self.metrics == metrics
        {
            return;
        }
        let mut buffer = Buffer::new(text_system.font_system(), metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, Some(metrics.line_height));
        let mut base = attrs(family);
        if self.italic {
            base = base.style(cupride_render::text::cosmic_text::Style::Italic);
        }
        if spans.is_empty() {
            buffer.set_text(text, &base, Shaping::Advanced, None);
        } else {
            let mut rich = Vec::new();
            let mut at = 0;
            for (range, color) in spans {
                let (start, end) = (range.start.min(text.len()), range.end.min(text.len()));
                if start < at || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                    continue;
                }
                if at < start {
                    rich.push((&text[at..start], base.clone()));
                }
                let colored = base
                    .clone()
                    .color(cupride_render::text::cosmic_text::Color::rgba(
                        color.r, color.g, color.b, color.a,
                    ));
                rich.push((&text[start..end], colored));
                at = end;
            }
            if at < text.len() {
                rich.push((&text[at..], base.clone()));
            }
            buffer.set_rich_text(rich, &base, Shaping::Advanced, None);
        }
        buffer.shape_until_scroll(text_system.font_system(), false);
        self.width = buffer
            .layout_runs()
            .map(|run| run.line_w)
            .fold(0.0, f32::max);
        self.buffer = Some(buffer);
        self.text = text.to_owned();
        self.spans = spans.to_vec();
        self.family = family.to_owned();
        self.metrics = metrics;
    }

    /// Texte affiché.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Largeur du texte, en pixels physiques.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Abscisse de la position `index` (en octets) depuis le début du texte.
    pub fn x_at(&self, index: usize) -> f32 {
        let Some(buffer) = &self.buffer else {
            return 0.0;
        };
        let mut end = 0.0_f32;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                if (glyph.start..glyph.end).contains(&index) {
                    let span = (glyph.end - glyph.start).max(1) as f32;
                    return glyph.x + glyph.w * (index - glyph.start) as f32 / span;
                }
                end = end.max(glyph.x + glyph.w);
            }
        }
        end
    }

    /// Élément de dessin, à la position (`left`, `top`), découpé par `clip` ; `None` tant que
    /// le texte n'a pas été mis en forme.
    pub fn item(&self, left: f32, top: f32, clip: Rect, color: Color) -> Option<TextItem<'_>> {
        Some(TextItem {
            buffer: self.buffer.as_ref()?,
            left,
            top,
            clip,
            color,
        })
    }
}
