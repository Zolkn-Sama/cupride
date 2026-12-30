//! Vue d'un document : lignes visibles mises en forme et dessinées, sélections et curseurs.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use cupride_core::Document;
use cupride_core::config::{Config, LineNumbers};
use cupride_core::layout::PanelId;
use cupride_core::syntax::Highlight;
use cupride_core::text::Selections;
use cupride_core::text::TextBuffer;
use cupride_render::text::{Buffer, Metrics, Shaping, Wrap, cosmic_text};
use cupride_render::{Color, Frame, Layer, Quad, Rect, TextItem, TextSystem};

use crate::gutter::{self, BreakpointMark, GitMark, Gutter, GutterMarker, MARKER_LANE, NUMBER_GAP};
use crate::label::attrs;
use crate::scroll::Scroll;
use crate::theme::{SyntaxColors, Theme};
use crate::wrap::{MAX_WRAPPED_BYTES, Wrapping, segments};

/// Marge intérieure de la zone de texte, en pixels logiques.
const PADDING: f32 = 8.0;

/// Affiché après la ligne d'en-tête d'un pli.
const ELLIPSIS: &str = "…";

/// Épaisseur du curseur, en pixels logiques.
const CURSOR_WIDTH: f32 = 2.0;

/// Lignes parcourues par cran de molette.
pub const WHEEL_LINES: f32 = 3.0;

/// Réglages d'affichage, en pixels logiques.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewSettings {
    /// Famille de police (`monospace` ou un nom).
    pub font_family: String,
    /// Taille de police.
    pub font_size: f32,
    /// Hauteur de ligne, en multiple de la taille.
    pub line_height: f32,
    /// Surlignage de la ligne du curseur principal.
    pub highlight_current_line: bool,
    /// Numéros de ligne dans la gouttière.
    pub line_numbers: LineNumbers,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self::from_config(&Config::default())
    }
}

impl ViewSettings {
    /// Réglages tirés de la configuration, bornés à des valeurs utilisables.
    pub fn from_config(config: &Config) -> Self {
        Self {
            font_family: config.font.family.clone(),
            font_size: config.font.size.clamp(4.0, 200.0),
            line_height: config.font.line_height.clamp(0.8, 4.0),
            highlight_current_line: config.view.highlight_current_line,
            line_numbers: config.view.line_numbers,
        }
    }

    /// Police et dimensions de l'interface à l'échelle `scale`, alignées sur celles de l'éditeur.
    pub fn style(&self, scale: f32) -> crate::style::Style {
        crate::style::Style {
            family: self.font_family.clone(),
            font_size: self.font_size * scale,
            line_height: (self.font_size * self.line_height * scale).round(),
            scale,
        }
    }

    /// Les deux réglages donnent-ils la même mise en forme du texte ?
    fn same_shaping(&self, other: &Self) -> bool {
        self.font_family == other.font_family
            && self.font_size == other.font_size
            && self.line_height == other.line_height
    }
}

/// Affichage des lignes d'un document : retour à la ligne, espaces et fins de ligne visibles,
/// règles verticales.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayOptions {
    /// Retour à la ligne visuel.
    pub wrap: bool,
    /// Espaces et tabulations visibles.
    pub whitespace: bool,
    /// Fins de ligne visibles.
    pub line_endings: bool,
    /// Règles verticales, aux colonnes indiquées.
    pub rulers: Vec<usize>,
}

/// Une rangée mise en forme (une ligne, ou un morceau de ligne avec le retour à la ligne),
/// gardée tant que son texte ne change pas.
struct CachedLine {
    hash: u64,
    /// Ligne du document.
    line: usize,
    /// C'est le dernier morceau de la ligne (celui de sa fin).
    last: bool,
    /// Position du début de la rangée dans le document, mise à jour à chaque préparation.
    start: usize,
    /// Longueur du contenu, sans la fin de ligne.
    len: usize,
    /// Texte en cours de composition (IME) affiché dans cette ligne : position dans la ligne et
    /// longueur, en octets.
    preedit: Option<(usize, usize)>,
    /// Indices du serveur de langage affichés dans la rangée : position dans le contenu et
    /// longueur, en octets, triés.
    hints: Vec<(usize, usize)>,
    buffer: Buffer,
}

impl CachedLine {
    /// Texte inséré à l'affichage, dans l'ordre : (position dans le contenu, longueur). À une
    /// même position, le texte en composition passe avant l'indice.
    fn inserts(&self) -> Vec<(usize, usize)> {
        let mut inserts: Vec<(usize, usize, bool)> = self
            .hints
            .iter()
            .map(|&(at, len)| (at, len, true))
            .collect();
        if let Some((at, len)) = self.preedit {
            inserts.push((at, len, false));
        }
        inserts.sort_by_key(|&(at, _, hint)| (at, hint));
        inserts.into_iter().map(|(at, len, _)| (at, len)).collect()
    }

    /// Position dans le texte affiché de la position `index` du contenu. Le curseur reste
    /// avant un indice placé à sa position, mais après le texte en composition.
    fn shaped(&self, index: usize) -> usize {
        let hints: usize = self
            .hints
            .iter()
            .filter(|(at, _)| *at < index)
            .map(|(_, len)| len)
            .sum();
        let preedit = match self.preedit {
            Some((at, len)) if index >= at => len,
            _ => 0,
        };
        index + hints + preedit
    }

    /// Position dans le contenu de la position `shaped` du texte affiché ; dans un texte inséré,
    /// sa position.
    fn content_index(&self, shaped: usize) -> usize {
        let mut extra = 0;
        for (at, len) in self.inserts() {
            let start = at + extra;
            if shaped < start {
                break;
            }
            if shaped < start + len {
                return at;
            }
            extra += len;
        }
        shaped.saturating_sub(extra).min(self.len)
    }

    /// La position `shaped` du texte affiché est-elle dans un texte inséré ?
    fn is_inserted(&self, shaped: usize) -> bool {
        let mut extra = 0;
        for (at, len) in self.inserts() {
            let start = at + extra;
            if shaped >= start && shaped < start + len {
                return true;
            }
            extra += len;
        }
        false
    }

    /// Début du texte en composition dans le texte affiché.
    fn preedit_start(&self) -> Option<(usize, usize)> {
        let (at, len) = self.preedit?;
        let hints: usize = self
            .hints
            .iter()
            .filter(|(h, _)| *h < at)
            .map(|(_, l)| l)
            .sum();
        Some((at + hints, len))
    }

    /// Abscisse de la position `index` du contenu de la ligne (en octets, sans le texte
    /// inséré), depuis le bord gauche du texte.
    fn x(&self, index: usize) -> f32 {
        x_at(&self.buffer, self.shaped(index))
    }
}

/// Forme du pointeur de la souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    /// Flèche.
    Default,
    /// Barre de texte : au-dessus d'une zone de texte.
    Text,
    /// Redimensionnement horizontal : au-dessus d'une séparation verticale.
    ResizeHorizontal,
    /// Redimensionnement vertical : au-dessus d'une séparation horizontale.
    ResizeVertical,
}

/// Texte en cours de composition par une méthode de saisie (IME), pas encore inséré.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preedit {
    /// Texte composé.
    pub text: String,
    /// Curseur dans ce texte (en octets), ou `None` pour le masquer.
    pub cursor: Option<usize>,
}

/// Vue d'un document dans un rectangle de la fenêtre.
///
/// Seules les lignes visibles sont mises en forme ; une ligne déjà mise en forme est réutilisée
/// tant que son texte, la police et l'échelle ne changent pas. Une vue rattachée à un panneau
/// ([`EditorView::for_panel`]) affiche les sélections de ce panneau : un même document peut être
/// affiché dans plusieurs vues, chacune avec son défilement et ses curseurs.
pub struct EditorView {
    /// Panneau affiché, dont la vue montre les sélections.
    panel: Option<PanelId>,
    settings: ViewSettings,
    /// Échelle : facteur de l'écran (DPI).
    scale: f32,
    /// Zone de la vue dans la fenêtre, en pixels physiques.
    bounds: Rect,
    /// Défilement horizontal et vertical, en pixels physiques.
    scroll: Scroll,
    /// Nombre de lignes du document, à la dernière préparation.
    line_count: usize,
    /// Plus grande largeur de ligne rencontrée, pour borner le défilement horizontal.
    content_width: f32,
    /// Le curseur principal doit être rendu visible à la prochaine préparation.
    reveal: bool,
    /// Texte en cours de composition, affiché au curseur principal.
    preedit: Option<Preedit>,
    /// Numéros de ligne mis en forme.
    gutter: Gutter,
    /// Marqueurs de la gouttière.
    markers: Vec<GutterMarker>,
    /// Changements depuis le dernier commit.
    git_marks: Vec<GitMark>,
    breakpoints: Vec<BreakpointMark>,
    /// Ligne où le programme débogué est arrêté, et sa couleur.
    execution_line: Option<(usize, Color)>,
    /// Occurrences de la recherche, triées : surlignées dans le texte.
    highlights: Arc<Vec<Range<usize>>>,
    /// Ligne du curseur principal, à la dernière préparation.
    cursor_line: usize,
    lines: HashMap<usize, CachedLine>,
    visible: Range<usize>,
    /// Largeur d'une tabulation (celle de l'indentation du document) : les lignes sont remises en
    /// forme quand elle change.
    tab_width: u16,
    /// Retour à la ligne, espaces visibles, règles.
    display: DisplayOptions,
    /// Découpe du document en rangées, avec le retour à la ligne.
    wrapping: Option<Wrapping>,
    /// Largeur d'une colonne (police à chasse fixe), mesurée à la première préparation.
    column_width: f32,
    /// Couleurs de la coloration syntaxique (celles du thème).
    syntax_colors: SyntaxColors,
    /// Coloration des lignes visibles, gardée tant que le texte, l'arbre et la plage ne changent
    /// pas.
    colored: Option<Colored>,
    /// Parenthèse à côté du curseur principal et sa correspondante, à surligner.
    brackets: Option<(usize, usize)>,
    /// Lignes masquées par des plis, triées et sans chevauchement.
    folded: Vec<Range<usize>>,
    /// Rangées masquées par les `i` premiers plis, pour `i` de 0 à leur nombre.
    fold_prefix: Vec<usize>,
    /// « … » affiché après la ligne d'en-tête d'un pli, mis en forme une fois.
    ellipsis: Option<Buffer>,
    /// Plages soulignées (diagnostics), triées par début, et leur couleur.
    underlines: Vec<(Range<usize>, cupride_render::Color)>,
    /// Ce dont viennent les soulignements : (génération des diagnostics, révision du document).
    underline_key: Option<(u64, u64)>,
}

/// Coloration syntaxique d'une plage du document.
struct Colored {
    /// Révision du document, version de son arbre syntaxique, plages colorées.
    key: (u64, u64, Vec<Range<usize>>),
    spans: Vec<(Range<usize>, Highlight)>,
    /// Lignes d'en-tête des blocs repliables visibles.
    foldable: Vec<usize>,
}

impl std::fmt::Debug for EditorView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorView")
            .field("panel", &self.panel)
            .field("settings", &self.settings)
            .field("scale", &self.scale)
            .field("bounds", &self.bounds)
            .field("visible", &self.visible)
            .finish_non_exhaustive()
    }
}

impl EditorView {
    /// Vue avec ces réglages, pour un écran d'échelle `scale`.
    pub fn new(settings: ViewSettings, scale: f32) -> Self {
        Self {
            panel: None,
            settings,
            scale,
            bounds: Rect::default(),
            scroll: Scroll::default(),
            line_count: 1,
            content_width: 0.0,
            reveal: false,
            preedit: None,
            gutter: Gutter::default(),
            markers: Vec::new(),
            git_marks: Vec::new(),
            breakpoints: Vec::new(),
            execution_line: None,
            highlights: Arc::default(),
            cursor_line: 0,
            lines: HashMap::new(),
            visible: 0..0,
            tab_width: 4,
            display: DisplayOptions::default(),
            wrapping: None,
            column_width: 0.0,
            syntax_colors: Theme::default().syntax,
            colored: None,
            brackets: None,
            folded: Vec::new(),
            fold_prefix: vec![0],
            ellipsis: None,
            underlines: Vec::new(),
            underline_key: None,
        }
    }

    /// Couleurs de la coloration syntaxique ; les lignes sont remises en forme si elles
    /// changent.
    pub fn set_syntax_colors(&mut self, colors: &SyntaxColors) {
        if &self.syntax_colors != colors {
            self.syntax_colors = colors.clone();
            self.lines.clear();
        }
    }

    /// Colore les plages `ranges` (les lignes visibles), sauf si c'est déjà fait.
    fn color_visible(&mut self, document: &Document, ranges: Vec<Range<usize>>) {
        let Some(syntax) = document.syntax() else {
            self.colored = None;
            return;
        };
        let key = (document.revision(), syntax.version(), ranges);
        if self.colored.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let buffer = document.buffer();
        let spans = key
            .2
            .iter()
            .flat_map(|range| syntax.highlights(buffer, range.clone()))
            .collect();
        let mut foldable: Vec<usize> = key
            .2
            .iter()
            .flat_map(|range| syntax.fold_regions(buffer, range.clone()))
            .map(|r| r.header)
            .collect();
        foldable.sort_unstable();
        foldable.dedup();
        self.colored = Some(Colored {
            key,
            spans,
            foldable,
        });
    }

    /// Lignes des rangées visibles, dans l'ordre, sans doublon.
    fn visible_line_list(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = self
            .visible
            .clone()
            .map(|row| self.line_of_row(row))
            .collect();
        lines.dedup();
        lines
    }

    /// Couleur de chaque morceau d'une rangée : `start` et `len` sont la place de la rangée dans
    /// le document ; `inserts`, le texte inséré à l'affichage (position dans le contenu,
    /// longueur, couleur), dans l'ordre. Les plages renvoyées couvrent tout le texte affiché.
    fn row_colors(
        &self,
        start: usize,
        len: usize,
        inserts: &[(usize, usize, Option<cupride_render::Color>)],
    ) -> Vec<(Range<usize>, Option<cupride_render::Color>)> {
        // Couleurs du contenu, en positions de la rangée.
        let mut base: Vec<(Range<usize>, Option<cupride_render::Color>)> = Vec::new();
        let mut at = 0;
        if let Some(colored) = &self.colored {
            let end = start + len;
            let first = colored.spans.partition_point(|(r, _)| r.end <= start);
            for (range, highlight) in colored.spans[first..].iter() {
                if range.start >= end {
                    break;
                }
                let local = range.start.max(start) - start..range.end.min(end) - start;
                if local.start > at {
                    base.push((at..local.start, None));
                }
                let from = local.start.max(at);
                if local.end > from {
                    base.push((
                        from..local.end,
                        Some(syntax_color(&self.syntax_colors, *highlight)),
                    ));
                    at = local.end;
                }
            }
        }
        if at < len {
            base.push((at..len, None));
        }
        // Le texte inséré, intercalé.
        let mut runs = Vec::new();
        let mut shift = 0;
        let mut pending = inserts.iter().peekable();
        for (range, color) in base {
            let mut from = range.start;
            while let Some(&&(p, l, c)) = pending.peek() {
                if p >= range.end {
                    break;
                }
                if p > from {
                    runs.push((from + shift..p + shift, color));
                }
                runs.push((p + shift..p + shift + l, c));
                shift += l;
                from = p.max(from);
                pending.next();
            }
            if range.end > from {
                runs.push((from + shift..range.end + shift, color));
            }
        }
        for &(p, l, c) in pending {
            runs.push((p + shift..p + shift + l, c));
            shift += l;
        }
        runs
    }

    /// Vue du panneau `panel` : elle affiche les sélections de ce panneau.
    pub fn for_panel(panel: PanelId, settings: ViewSettings, scale: f32) -> Self {
        Self {
            panel: Some(panel),
            ..Self::new(settings, scale)
        }
    }

    /// Panneau affiché.
    pub fn panel(&self) -> Option<PanelId> {
        self.panel
    }

    /// Sélections affichées : celles du panneau de la vue, ou celles du document.
    pub fn selections<'d>(&self, document: &'d Document) -> &'d Selections {
        match self.panel {
            Some(panel) => document.selections_in(panel),
            None => document.selections(),
        }
    }

    /// Réglages d'affichage.
    pub fn settings(&self) -> &ViewSettings {
        &self.settings
    }

    /// Change l'affichage des lignes (retour à la ligne, espaces visibles, règles).
    pub fn set_display(&mut self, display: DisplayOptions) {
        if display.wrap != self.display.wrap {
            self.lines.clear();
            self.wrapping = None;
            let [_, y] = self.scroll.position();
            self.scroll.jump_to([0.0, y]);
        }
        self.display = display;
    }

    /// Affichage des lignes.
    pub fn display(&self) -> &DisplayOptions {
        &self.display
    }

    /// Le retour à la ligne est-il appliqué ?
    pub fn is_wrapping(&self) -> bool {
        self.wrapping.is_some()
    }

    /// Change les réglages d'affichage ; si la police change, toutes les lignes seront remises
    /// en forme.
    pub fn set_settings(&mut self, settings: ViewSettings) {
        if !settings.same_shaping(&self.settings) {
            self.lines.clear();
            self.gutter.clear();
            self.ellipsis = None;
            self.content_width = 0.0;
            self.column_width = 0.0;
            self.wrapping = None;
        }
        self.settings = settings;
    }

    /// Change l'échelle : facteur de l'écran (DPI) multiplié par le zoom de l'interface. Le
    /// défilement suit, pour garder le même texte en haut de la vue.
    pub fn set_scale(&mut self, scale: f32) {
        if (scale - self.scale).abs() > f32::EPSILON && scale > 0.0 {
            // Verticalement, en lignes : la hauteur de ligne est arrondie au pixel.
            let [x, y] = self.scroll.position();
            let lines = y / self.line_height().max(1.0);
            let x = x * scale / self.scale;
            self.scale = scale;
            self.scroll.jump_to([x, lines * self.line_height()]);
            self.lines.clear();
            self.gutter.clear();
            self.ellipsis = None;
            self.content_width = 0.0;
            self.column_width = 0.0;
            self.wrapping = None;
        }
    }

    /// Place la vue dans la fenêtre, en pixels physiques.
    pub fn set_bounds(&mut self, bounds: Rect) {
        self.bounds = bounds;
    }

    /// Place de la vue dans la fenêtre.
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Police et dimensions de l'interface, alignées sur celles de l'éditeur.
    pub fn style(&self) -> crate::style::Style {
        self.settings.style(self.scale)
    }

    /// Échelle : facteur de l'écran multiplié par le zoom.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Hauteur d'une ligne, en pixels physiques.
    pub fn line_height(&self) -> f32 {
        (self.settings.font_size * self.settings.line_height * self.scale).round()
    }

    fn metrics(&self) -> Metrics {
        Metrics::new(self.settings.font_size * self.scale, self.line_height())
    }

    fn padding(&self) -> f32 {
        PADDING * self.scale
    }

    /// Nombre de lignes entièrement visibles : la taille d'une page.
    pub fn page_lines(&self) -> usize {
        ((self.bounds.height - 2.0 * self.padding()) / self.line_height().max(1.0)).floor() as usize
    }

    /// Lignes actuellement visibles.
    pub fn visible_lines(&self) -> Range<usize> {
        self.visible.clone()
    }

    /// Nombre de lignes mises en forme gardées en cache.
    pub fn cached_lines(&self) -> usize {
        self.lines.len()
    }

    /// Nombre de rangées affichées : les lignes, ou leurs morceaux avec le retour à la ligne,
    /// sans celles masquées par des plis.
    fn row_count(&self) -> usize {
        let all = self
            .wrapping
            .as_ref()
            .map_or(self.line_count, Wrapping::rows);
        all - self.folded_rows_before(self.line_count)
    }

    /// Première rangée de la ligne `line`, sans les plis.
    fn unfolded_row(&self, line: usize) -> usize {
        self.wrapping.as_ref().map_or(line, |w| w.first_row(line))
    }

    /// Rangées masquées par les plis avant la ligne `line` (celles d'un pli qui la contient
    /// comprises jusqu'à elle).
    fn folded_rows_before(&self, line: usize) -> usize {
        // Plis entièrement avant la ligne, puis celui qui la contient.
        let full = self.folded.partition_point(|r| r.end <= line);
        let mut rows = self.fold_prefix.get(full).copied().unwrap_or_default();
        if let Some(range) = self.folded.get(full)
            && range.start < line
        {
            rows += self.unfolded_row(line) - self.unfolded_row(range.start);
        }
        rows
    }

    /// Première rangée de la ligne `line`. Une ligne masquée a la rangée de la ligne qui suit
    /// son pli.
    fn first_row(&self, line: usize) -> usize {
        self.unfolded_row(line) - self.folded_rows_before(line)
    }

    /// Ligne de la rangée `row`.
    fn line_of_row(&self, row: usize) -> usize {
        // Rangée sans les plis : chaque pli qui commence avant elle, en rangées affichées, la
        // repousse de ses rangées masquées. Ces débuts croissent : recherche par dichotomie.
        let shown_start = |i: usize| {
            self.unfolded_row(self.folded[i].start) - self.fold_prefix.get(i).copied().unwrap_or(0)
        };
        let (mut low, mut high) = (0, self.folded.len());
        while low < high {
            let middle = (low + high) / 2;
            if shown_start(middle) <= row {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let unfolded = row + self.fold_prefix.get(low).copied().unwrap_or(0);
        self.wrapping
            .as_ref()
            .map_or(unfolded, |w| w.line_of(unfolded))
    }

    /// La ligne `line` est l'en-tête d'un pli (la suivante est masquée).
    fn is_fold_header(&self, line: usize) -> bool {
        self.folded
            .binary_search_by_key(&(line + 1), |r| r.start)
            .is_ok()
    }

    /// Morceaux de la ligne `text`, un par rangée.
    fn line_segments(&self, text: &str) -> Vec<Range<usize>> {
        match &self.wrapping {
            Some(w) => segments(text, w.columns, w.tab),
            None => std::iter::once(0..text.len()).collect(),
        }
    }

    /// Rangée de la position `offset` : à la fin d'un morceau qui n'est pas le dernier de sa
    /// ligne, la rangée suivante.
    fn row_of_offset(&self, buffer: &impl TextBuffer, offset: usize) -> usize {
        let line = buffer.byte_to_line(offset).unwrap_or_default();
        if self.wrapping.is_none() {
            return self.first_row(line);
        }
        let start = buffer.line_to_byte(line).unwrap_or_default();
        let text = buffer.line(line).unwrap_or_default();
        let local = offset.saturating_sub(start);
        let segments = self.line_segments(&text);
        let index = segments
            .iter()
            .position(|r| local < r.end)
            .unwrap_or(segments.len().saturating_sub(1));
        self.first_row(line) + index
    }

    /// Rangées de la ligne `line`.
    fn rows_of_line(&self, line: usize) -> Range<usize> {
        self.first_row(line)..self.first_row(line + 1).max(self.first_row(line) + 1)
    }

    /// Mesure la largeur d'une colonne (police à chasse fixe).
    fn measure_column(&mut self, text: &mut TextSystem) {
        if self.column_width > 0.0 {
            return;
        }
        let metrics = self.metrics();
        let mut probe = Buffer::new(text.font_system(), metrics);
        probe.set_wrap(Wrap::None);
        probe.set_text(
            "0000000000",
            &attrs(&self.settings.font_family),
            Shaping::Advanced,
            None,
        );
        probe.shape_until_scroll(text.font_system(), false);
        self.column_width = (x_at(&probe, 10) / 10.0).max(1.0);
    }

    /// Lignes visibles pour un document de `line_count` lignes.
    fn compute_visible(&self, line_count: usize) -> Range<usize> {
        let line_height = self.line_height().max(1.0);
        let first = ((self.scroll_y() - self.padding()) / line_height)
            .floor()
            .max(0.0) as usize;
        let count = (self.bounds.height / line_height).ceil() as usize + 1;
        first.min(line_count)..(first + count).min(line_count)
    }

    /// Met en forme les lignes visibles de `document`. À appeler avant [`EditorView::frame`].
    pub fn prepare(&mut self, text: &mut TextSystem, document: &Document) {
        let buffer = document.buffer();
        let tab_width = u16::try_from(document.indent().width.clamp(1, 16)).unwrap_or(4);
        if tab_width != self.tab_width {
            self.tab_width = tab_width;
            self.lines.clear();
            self.content_width = 0.0;
        }
        self.line_count = buffer.len_lines();
        self.measure_column(text);
        if self.ellipsis.is_none() {
            let metrics = self.metrics();
            let mut shaped = Buffer::new(text.font_system(), metrics);
            shaped.set_wrap(Wrap::None);
            shaped.set_size(None, Some(metrics.line_height));
            shaped.set_text(
                ELLIPSIS,
                &attrs(&self.settings.font_family),
                Shaping::Advanced,
                None,
            );
            shaped.shape_until_scroll(text.font_system(), false);
            self.ellipsis = Some(shaped);
        }
        // Retour à la ligne : découpe refaite quand le texte, la largeur ou la tabulation changent.
        if self.display.wrap && buffer.len_bytes() <= MAX_WRAPPED_BYTES {
            let columns = self.wrap_columns();
            let tab = usize::from(self.tab_width);
            let stale = self.wrapping.as_ref().is_none_or(|w| {
                w.columns != columns
                    || w.tab != tab
                    || w.revision != document.revision()
                    || w.lines() != self.line_count
            });
            if stale {
                self.wrapping = Some(Wrapping::new(buffer, document.revision(), columns, tab));
                self.lines.clear();
            }
        } else if self.wrapping.take().is_some() {
            self.lines.clear();
        }
        // Plis : les rangées changent, les lignes en cache aussi.
        let folded = document.hidden_lines();
        if folded != self.folded.as_slice() {
            self.folded = folded.to_vec();
            self.lines.clear();
        }
        // Rangées masquées cumulées, pli par pli (elles dépendent du retour à la ligne).
        self.fold_prefix.clear();
        self.fold_prefix.push(0);
        for index in 0..self.folded.len() {
            let range = &self.folded[index];
            let rows = self.unfolded_row(range.end) - self.unfolded_row(range.start);
            let total = self.fold_prefix[index] + rows;
            self.fold_prefix.push(total);
        }
        self.scroll.clamp(self.max_scroll());
        let head = self.selections(document).primary().head;
        let reveal = std::mem::take(&mut self.reveal);
        if reveal {
            self.reveal_row(self.row_of_offset(buffer, head));
        }
        self.visible = self.compute_visible(self.row_count());
        // Les rangées sorties de l'écran sont oubliées : la mémoire reste proportionnelle à
        // l'écran.
        let visible = self.visible.clone();
        self.lines.retain(|row, _| visible.contains(row));

        // Coloration syntaxique des seules lignes visibles : par suites de lignes consécutives,
        // les plis coupant l'écran.
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for line in self.visible_line_list() {
            let start = buffer.line_to_byte(line).unwrap_or_default();
            let end = buffer
                .line_range(line)
                .map_or(buffer.len_bytes(), |r| r.end);
            match ranges.last_mut() {
                Some(last) if last.end == start => last.end = end,
                _ => ranges.push(start..end),
            }
        }
        self.color_visible(document, ranges);

        self.brackets = cupride_core::brackets::bracket_pair(document, head);

        let metrics = self.metrics();
        let family = self.settings.font_family.clone();
        let head_line = buffer.byte_to_line(head).unwrap_or_default();
        let mut current: Option<(usize, usize, String, Vec<Range<usize>>)> = None;
        for row in self.visible.clone() {
            let line = self.line_of_row(row);
            if current.as_ref().is_none_or(|(l, ..)| *l != line) {
                let start = buffer.line_to_byte(line).unwrap_or_default();
                let text = buffer.line(line).unwrap_or_default();
                let segments = self.line_segments(&text);
                current = Some((line, start, text, segments));
            }
            let Some((_, line_start, line_text, segments)) = &current else {
                continue;
            };
            let index = (row - self.first_row(line)).min(segments.len() - 1);
            let segment = segments[index].clone();
            let last = index + 1 == segments.len();
            let start = line_start + segment.start;
            let row_text = &line_text[segment.clone()];
            let len = row_text.len();
            // Texte inséré à l'affichage, sans être dans le document : le texte en composition
            // au curseur, et les indices du serveur de langage.
            let mut inserts: Vec<(usize, String, Option<cupride_render::Color>, bool)> = Vec::new();
            let mut preedit = None;
            let holds_head = head >= start && (head < start + len || (last && head == start + len));
            if line == head_line
                && holds_head
                && let Some(composing) = self.preedit.as_ref().filter(|p| !p.text.is_empty())
            {
                let at = head.saturating_sub(start).min(len);
                if row_text.is_char_boundary(at) {
                    inserts.push((at, composing.text.clone(), None, false));
                    preedit = Some((at, composing.text.len()));
                }
            }
            let row_end = start + len;
            let first_hint = document.inlay_hints().partition_point(|(o, _)| *o < start);
            for (offset, label) in &document.inlay_hints()[first_hint..] {
                if *offset > row_end || (*offset == row_end && !last) {
                    break;
                }
                let at = offset - start;
                if row_text.is_char_boundary(at) {
                    inserts.push((at, label.clone(), Some(self.syntax_colors.comment), true));
                }
            }
            inserts.sort_by_key(|(at, _, _, hint)| (*at, *hint));
            let hints: Vec<(usize, usize)> = inserts
                .iter()
                .filter(|(.., hint)| *hint)
                .map(|(at, text, ..)| (*at, text.len()))
                .collect();
            let mut content = String::with_capacity(len);
            let mut from = 0;
            for (at, text, ..) in &inserts {
                content.push_str(&row_text[from..*at]);
                content.push_str(text);
                from = *at;
            }
            content.push_str(&row_text[from..]);
            let spans: Vec<(usize, usize, Option<cupride_render::Color>)> = inserts
                .iter()
                .map(|(at, text, color, _)| (*at, text.len(), *color))
                .collect();
            let colors = self.row_colors(start, len, &spans);
            let hash = hash_line(&content, &colors);
            if let Some(cached) = self.lines.get_mut(&row)
                && cached.hash == hash
            {
                cached.line = line;
                cached.last = last;
                cached.start = start;
                cached.len = len;
                cached.preedit = preedit;
                cached.hints = hints;
                continue;
            }
            let mut shaped = Buffer::new(text.font_system(), metrics);
            shaped.set_wrap(Wrap::None);
            shaped.set_tab_width(self.tab_width);
            shaped.set_size(None, Some(metrics.line_height));
            let base = attrs(&family);
            let spans = colors.iter().map(|(range, color)| {
                let attrs = match color {
                    Some(c) => base
                        .clone()
                        .color(cosmic_text::Color::rgba(c.r, c.g, c.b, c.a)),
                    None => base.clone(),
                };
                (&content[range.clone()], attrs)
            });
            shaped.set_rich_text(spans, &base, Shaping::Advanced, None);
            shaped.shape_until_scroll(text.font_system(), false);
            self.content_width = self.content_width.max(x_at(&shaped, content.len()));
            self.lines.insert(
                row,
                CachedLine {
                    hash,
                    line,
                    last,
                    start,
                    len,
                    preedit,
                    hints,
                    buffer: shaped,
                },
            );
        }
        self.cursor_line = head_line;
        let lines = self.visible_line_list();
        self.gutter.prepare(
            text,
            metrics,
            &attrs(&family),
            &lines,
            head_line,
            self.settings.line_numbers,
        );
        if reveal && self.wrapping.is_none() {
            self.reveal_column(buffer, head);
        }
        // À la première préparation, la gouttière n'était pas encore mesurée : la largeur en
        // colonnes a pu changer, la découpe est refaite tout de suite.
        if let Some(wrapping) = &self.wrapping
            && wrapping.columns != self.wrap_columns()
        {
            self.reveal |= reveal;
            self.prepare(text, document);
        }
    }

    /// Largeur de la zone de texte, en colonnes, pour le retour à la ligne.
    fn wrap_columns(&self) -> usize {
        let width = self.text_area().width - 2.0 * self.padding();
        ((width / self.column_width.max(1.0)).floor() as usize).max(8)
    }

    /// Occurrences de la recherche à surligner (triées, sans chevauchement) ; vide pour n'en
    /// surligner aucune.
    pub fn set_highlights(&mut self, highlights: Arc<Vec<Range<usize>>>) {
        self.highlights = highlights;
    }

    /// Occurrences surlignées.
    pub fn highlights(&self) -> &[Range<usize>] {
        &self.highlights
    }

    /// Plages à souligner (diagnostics) et leur couleur, pour le document à la révision et à la
    /// génération des diagnostics `key` ; rien n'est refait si `key` n'a pas changé.
    pub fn set_underlines(
        &mut self,
        key: (u64, u64),
        compute: impl FnOnce() -> Vec<(Range<usize>, cupride_render::Color)>,
    ) {
        if self.underline_key == Some(key) {
            return;
        }
        let mut underlines = compute();
        underlines.sort_by_key(|(r, _)| r.start);
        self.underlines = underlines;
        self.underline_key = Some(key);
    }

    /// Plages soulignées.
    pub fn underlines(&self) -> &[(Range<usize>, cupride_render::Color)] {
        &self.underlines
    }

    /// Souligne la plage `range` (au moins un caractère), sur chacune de ses rangées visibles.
    fn push_underline(
        &self,
        frame: &mut Layer<'_>,
        buffer: &impl TextBuffer,
        range: Range<usize>,
        color: cupride_render::Color,
    ) {
        let text_area = self.text_area();
        let thickness = (2.0 * self.scale).round().max(1.0);
        let first = self
            .row_of_offset(buffer, range.start)
            .max(self.visible.start);
        let last = (self.row_of_offset(buffer, range.end) + 1).min(self.visible.end);
        for row in first..last {
            let Some(cached) = self.lines.get(&row) else {
                continue;
            };
            let end = cached.start + cached.len;
            if range.end < cached.start || range.start > end {
                continue;
            }
            let from = range.start.saturating_sub(cached.start).min(cached.len);
            let to = range.end.saturating_sub(cached.start).min(cached.len);
            let left = cached.x(from);
            // Plage vide (ou en fin de ligne) : la largeur d'un caractère.
            let right = cached.x(to).max(left + self.column_width.max(thickness));
            let rect = Rect::new(
                self.text_left() + left,
                self.line_top(row) + self.line_height() - thickness,
                right - left,
                thickness,
            );
            frame
                .quads
                .push(Quad::new(rect.intersect(&text_area), color));
        }
    }

    /// Ligne où le programme débogué est arrêté (surlignée de `color`), ou aucune.
    pub fn set_execution_line(&mut self, line: Option<(usize, Color)>) {
        self.execution_line = line;
    }

    /// Remplace les points d'arrêt affichés dans la gouttière.
    pub fn set_breakpoints(&mut self, breakpoints: Vec<BreakpointMark>) {
        self.breakpoints = breakpoints;
    }

    /// Ligne dont la colonne des marqueurs est sous le point (`x`, `y`), hors marqueur de
    /// pli : un clic y pose ou retire un point d'arrêt (sur les numéros, il place le curseur).
    pub fn gutter_line_at(&self, x: f32, y: f32) -> Option<usize> {
        let lane = self.marker_lane().min(self.gutter_width());
        if !self.bounds.contains(x, y) || x >= self.bounds.x + lane {
            return None;
        }
        if self.fold_line_at(x, y).is_some() {
            return None;
        }
        let row =
            (y - self.bounds.y - self.padding() + self.scroll_y()) / self.line_height().max(1.0);
        if row < 0.0 || row as usize >= self.row_count() {
            return None;
        }
        Some(self.line_of_row(row as usize))
    }

    /// Remplace les marqueurs de la gouttière.
    pub fn set_markers(&mut self, markers: Vec<GutterMarker>) {
        self.markers = markers;
    }

    /// Remplace les marques des changements depuis le dernier commit.
    pub fn set_git_marks(&mut self, marks: Vec<GitMark>) {
        self.git_marks = marks;
    }

    /// Marques Git affichées (tests).
    pub fn git_marks(&self) -> &[GitMark] {
        &self.git_marks
    }

    /// Largeur de la colonne des marqueurs.
    fn marker_lane(&self) -> f32 {
        (MARKER_LANE * self.scale).round()
    }

    /// Largeur réservée aux numéros (chiffres et espace avant le texte), nulle sans numéros.
    fn numbers_width(&self) -> f32 {
        if self.settings.line_numbers == LineNumbers::Off {
            return 0.0;
        }
        let digits = gutter::digits(self.line_count) as f32;
        (digits * self.gutter.digit_width + NUMBER_GAP * self.scale).round()
    }

    /// Largeur de la gouttière.
    pub fn gutter_width(&self) -> f32 {
        self.marker_lane() + self.numbers_width()
    }

    /// Zone du texte : la vue sans la gouttière.
    fn text_area(&self) -> Rect {
        let gutter = self.gutter_width().min(self.bounds.width);
        Rect::new(
            self.bounds.x + gutter,
            self.bounds.y,
            self.bounds.width - gutter,
            self.bounds.height,
        )
    }

    /// Défilement vertical actuel.
    fn scroll_y(&self) -> f32 {
        self.scroll.position()[1]
    }

    /// Défilement horizontal actuel.
    fn scroll_x(&self) -> f32 {
        self.scroll.position()[0]
    }

    /// Défilement maximal : la dernière ligne peut monter jusqu'en haut de la vue ; à droite,
    /// jusqu'à la fin de la plus longue ligne vue, plus une marge.
    fn max_scroll(&self) -> [f32; 2] {
        let max_y = self.row_count().saturating_sub(1) as f32 * self.line_height();
        if self.wrapping.is_some() {
            // Avec le retour à la ligne, rien ne dépasse à droite.
            return [0.0, max_y];
        }
        let max_x = self.content_width + 2.0 * self.padding() + self.reveal_margin()
            - self.text_area().width;
        [max_x.max(0.0), max_y]
    }

    /// Marge horizontale gardée autour du curseur rendu visible.
    fn reveal_margin(&self) -> f32 {
        (self.settings.font_size * self.scale * 2.0).round()
    }

    /// Fait défiler de (`dx`, `dy`) pixels physiques ; avec `smooth`, le mouvement est animé
    /// (molette), sinon immédiat (pavé tactile).
    pub fn scroll_by(&mut self, dx: f32, dy: f32, smooth: bool, now: Instant) {
        let [x, y] = if smooth {
            self.scroll.target()
        } else {
            self.scroll.position()
        };
        let [max_x, max_y] = self.max_scroll();
        let target = [(x + dx).clamp(0.0, max_x), (y + dy).clamp(0.0, max_y)];
        if smooth {
            self.scroll.animate_to(target, now);
        } else {
            self.scroll.jump_to(target);
        }
    }

    /// Défilement actuel, indépendant de l'écran : ligne en haut de la vue et décalage horizontal
    /// en pixels logiques.
    pub fn scroll_position(&self) -> cupride_core::session::ScrollPosition {
        let [x, y] = self.scroll.target();
        cupride_core::session::ScrollPosition {
            line: y / self.line_height().max(1.0),
            x: x / self.scale,
        }
    }

    /// Place le défilement (session restaurée) ; il est borné à la prochaine préparation.
    pub fn set_scroll_position(&mut self, position: cupride_core::session::ScrollPosition) {
        let line = if position.line.is_finite() {
            position.line.max(0.0)
        } else {
            0.0
        };
        let x = if position.x.is_finite() {
            position.x.max(0.0)
        } else {
            0.0
        };
        self.scroll
            .jump_to([x * self.scale, line * self.line_height()]);
    }

    /// Avance l'animation de défilement ; renvoie vrai s'il faut encore redessiner.
    pub fn tick(&mut self, now: Instant) -> bool {
        self.scroll.tick(now)
    }

    /// Une animation de défilement est-elle en cours ?
    pub fn is_scrolling(&self) -> bool {
        self.scroll.is_animating()
    }

    /// Texte en cours de composition par l'IME, affiché au curseur principal ; `None` quand la
    /// composition est finie ou abandonnée.
    pub fn set_preedit(&mut self, preedit: Option<Preedit>) {
        if preedit != self.preedit {
            self.preedit = preedit;
            self.reveal = true;
        }
    }

    /// Demande que le curseur principal soit rendu visible à la prochaine préparation : la vue
    /// suit le curseur.
    pub fn follow_cursor(&mut self) {
        self.reveal = true;
    }

    /// Fait défiler verticalement, au minimum, pour que la rangée `line` soit entièrement visible.
    fn reveal_row(&mut self, line: usize) {
        let line_height = self.line_height();
        let top = self.padding() + line as f32 * line_height;
        let [x, y] = self.scroll.position();
        let y = if top - self.padding() < y {
            top - self.padding()
        } else if top + line_height + self.padding() > y + self.bounds.height {
            top + line_height + self.padding() - self.bounds.height
        } else {
            y
        };
        self.scroll.jump_to([x, y]);
        self.scroll.clamp(self.max_scroll());
    }

    /// Fait défiler horizontalement, au minimum, pour que la position `offset` soit visible.
    fn reveal_column(&mut self, buffer: &impl TextBuffer, offset: usize) {
        let row = self.row_of_offset(buffer, offset);
        let Some(cached) = self.lines.get(&row) else {
            return;
        };
        let cursor = self.padding() + cached.x(offset.saturating_sub(cached.start));
        let margin = self.reveal_margin();
        let [x, y] = self.scroll.position();
        let x = if cursor - margin < x {
            cursor - margin
        } else if cursor + margin > x + self.text_area().width {
            cursor + margin - self.text_area().width
        } else {
            x
        };
        self.scroll.jump_to([x, y]);
        self.scroll.clamp(self.max_scroll());
    }

    /// Bord gauche du texte, en pixels physiques.
    fn text_left(&self) -> f32 {
        self.text_area().x + self.padding() - self.scroll_x()
    }

    /// Haut de la rangée `line`, en pixels physiques.
    fn line_top(&self, line: usize) -> f32 {
        self.bounds.y + self.padding() + line as f32 * self.line_height() - self.scroll_y()
    }

    /// Largeur réservée au saut de ligne d'une sélection qui continue sur la ligne suivante.
    fn newline_width(&self) -> f32 {
        (self.settings.font_size * self.scale * 0.5).round()
    }

    /// Liste de dessin de la vue, à partir des lignes préparées : ligne courante, sélections,
    /// texte, puis curseurs si `cursors_visible`.
    pub fn frame(&self, theme: &Theme, document: &Document, cursors_visible: bool) -> Frame<'_> {
        let mut frame = Frame::new(theme.background);
        self.draw(frame.base(), theme, document, cursors_visible);
        frame
    }

    /// Dessine la vue dans la couche `frame` : fond, ligne courante, sélections, texte,
    /// gouttière, puis curseurs si `cursors_visible`.
    pub fn draw<'a>(
        &'a self,
        frame: &mut Layer<'a>,
        theme: &Theme,
        document: &Document,
        cursors_visible: bool,
    ) {
        frame.quads.push(Quad::new(self.bounds, theme.background));
        let line_height = self.line_height();
        let selections = self.selections(document);
        let buffer = document.buffer();
        let line_of = |offset: usize| buffer.byte_to_line(offset).unwrap_or_default();
        let text_area = self.text_area();

        if self.settings.highlight_current_line {
            let line = line_of(selections.primary().head);
            for row in self.rows_of_line(line) {
                if !self.visible.contains(&row) {
                    continue;
                }
                let rect = Rect::new(
                    self.bounds.x,
                    self.line_top(row),
                    self.bounds.width,
                    line_height,
                );
                frame
                    .quads
                    .push(Quad::new(rect.intersect(&self.bounds), theme.current_line));
            }
        }

        // Ligne où le programme débogué est arrêté : surlignée sur toute la largeur.
        if let Some((line, color)) = self.execution_line {
            for row in self.rows_of_line(line) {
                if !self.visible.contains(&row) {
                    continue;
                }
                let rect = Rect::new(
                    self.bounds.x,
                    self.line_top(row),
                    self.bounds.width,
                    line_height,
                );
                frame
                    .quads
                    .push(Quad::new(rect.intersect(&self.bounds), color));
            }
        }

        // Règles verticales.
        for &column in &self.display.rulers {
            let x = (self.text_left() + column as f32 * self.column_width).round();
            let rect = Rect::new(
                x,
                text_area.y,
                self.scale.round().max(1.0),
                text_area.height,
            );
            frame
                .quads
                .push(Quad::new(rect.intersect(&text_area), theme.border));
        }

        // Occurrences de la recherche visibles : retrouvées par dichotomie.
        if let (Some(first), Some(last)) = (
            self.lines.get(&self.visible.start),
            self.visible
                .end
                .checked_sub(1)
                .and_then(|l| self.lines.get(&l)),
        ) {
            let (from, to) = (first.start, last.start + last.len + 1);
            let start = self.highlights.partition_point(|m| m.end <= from);
            for found in self.highlights[start..]
                .iter()
                .take_while(|m| m.start <= to)
            {
                self.push_range(frame, buffer, found.clone(), theme.search_match());
            }
        }

        // Diagnostics visibles, soulignés.
        if let (Some(first), Some(last)) = (
            self.lines.get(&self.visible.start),
            self.visible
                .end
                .checked_sub(1)
                .and_then(|l| self.lines.get(&l)),
        ) {
            let (from, to) = (first.start, last.start + last.len + 1);
            for (range, color) in self
                .underlines
                .iter()
                .filter(|(r, _)| r.end >= from && r.start <= to)
            {
                self.push_underline(frame, buffer, range.clone(), *color);
            }
        }

        // Parenthèse à côté du curseur principal et sa correspondante.
        if let Some(pair) = self.brackets {
            for at in [pair.0, pair.1] {
                self.push_range(frame, buffer, at..at + 1, theme.bracket_match());
            }
        }

        for selection in selections.iter().filter(|s| !s.is_empty()) {
            self.push_range(frame, buffer, selection.range(), theme.selection);
        }

        for line in self.visible.clone() {
            let Some(cached) = self.lines.get(&line) else {
                continue;
            };
            frame.texts.push(TextItem {
                buffer: &cached.buffer,
                left: self.text_left(),
                top: self.line_top(line),
                clip: text_area,
                color: theme.foreground,
            });
        }
        // « … » après l'en-tête de chaque pli visible.
        if let Some(ellipsis) = &self.ellipsis {
            for row in self.visible.clone() {
                let Some(rect) = self.ellipsis_rect(row) else {
                    continue;
                };
                frame
                    .quads
                    .push(Quad::new(rect.intersect(&text_area), theme.bracket_match()));
                frame.texts.push(TextItem {
                    buffer: ellipsis,
                    left: rect.x + (4.0 * self.scale).round(),
                    top: rect.y,
                    clip: text_area,
                    color: theme.muted,
                });
            }
        }
        self.draw_gutter(frame, theme);
        if self.display.whitespace || self.display.line_endings {
            self.draw_whitespace(frame, theme);
        }

        // Texte en composition : souligné.
        let head_line = self.row_of_offset(buffer, selections.primary().head);
        if let Some((cached, (at, len))) = self
            .lines
            .get(&head_line)
            .and_then(|c| c.preedit_start().map(|p| (c, p)))
        {
            let thickness = self.scale.round().max(1.0);
            let left = x_at(&cached.buffer, at);
            let right = x_at(&cached.buffer, at + len);
            let rect = Rect::new(
                self.text_left() + left,
                self.line_top(head_line) + line_height - 2.0 * thickness,
                right - left,
                thickness,
            );
            frame
                .overlays
                .push(Quad::new(rect.intersect(&text_area), theme.foreground));
        }

        if cursors_visible {
            let width = (CURSOR_WIDTH * self.scale).round().max(1.0);
            for selection in selections.iter() {
                if let Some(rect) = self.cursor_rect(buffer, selection.head, width) {
                    frame
                        .overlays
                        .push(Quad::new(rect.intersect(&text_area), theme.cursor));
                }
            }
        }
    }

    /// Rectangles d'une plage du texte, rangée par rangée, sur les rangées visibles.
    fn push_range(
        &self,
        frame: &mut Layer<'_>,
        buffer: &impl TextBuffer,
        range: Range<usize>,
        color: cupride_render::Color,
    ) {
        let text_area = self.text_area();
        let first = self
            .row_of_offset(buffer, range.start)
            .max(self.visible.start);
        let last = (self.row_of_offset(buffer, range.end) + 1).min(self.visible.end);
        for row in first..last {
            let Some(cached) = self.lines.get(&row) else {
                continue;
            };
            let end = cached.start + cached.len;
            if range.end < cached.start || range.start > end {
                continue;
            }
            let from = range.start.saturating_sub(cached.start).min(cached.len);
            let to = range.end.saturating_sub(cached.start).min(cached.len);
            let mut right = cached.x(to);
            // La plage continue après la fin de la ligne : le saut de ligne est inclus.
            if cached.last && range.end > end {
                right += self.newline_width();
            }
            let left = cached.x(from);
            let rect = Rect::new(
                self.text_left() + left,
                self.line_top(row),
                right - left,
                self.line_height(),
            );
            frame
                .quads
                .push(Quad::new(rect.intersect(&text_area), color));
        }
    }

    /// Espaces (points), tabulations (traits) et fins de ligne (petit coude) des rangées
    /// visibles, discrets.
    fn draw_whitespace(&self, frame: &mut Layer<'_>, theme: &Theme) {
        let text_area = self.text_area();
        let muted = theme.muted;
        let color = cupride_render::Color::rgba(muted.r, muted.g, muted.b, 0x90);
        let dot = (2.0 * self.scale).round().max(1.0);
        let line = self.scale.round().max(1.0);
        for row in self.visible.clone() {
            let Some(cached) = self.lines.get(&row) else {
                continue;
            };
            let top = self.line_top(row);
            let middle = (top + self.line_height() / 2.0).round();
            if self.display.whitespace {
                let content = cached.buffer.lines.first().map_or("", |l| l.text());
                for (index, c) in content.char_indices() {
                    if cached.is_inserted(index) {
                        continue;
                    }
                    let local = cached.content_index(index);
                    let (left, right) = (cached.x(local), cached.x(local + c.len_utf8()));
                    let rect = match c {
                        ' ' => Rect::new(
                            (self.text_left() + (left + right - dot) / 2.0).round(),
                            middle - dot / 2.0,
                            dot,
                            dot,
                        ),
                        '\t' => Rect::new(
                            (self.text_left() + left + dot).round(),
                            middle,
                            (right - left - 2.0 * dot).max(dot),
                            line,
                        ),
                        _ => continue,
                    };
                    frame
                        .quads
                        .push(Quad::new(rect.intersect(&text_area), color));
                }
            }
            if self.display.line_endings && cached.last {
                let x = (self.text_left() + cached.x(cached.len) + dot).round();
                let width = (4.0 * self.scale).round();
                for rect in [
                    Rect::new(x + width, middle - width, line, width),
                    Rect::new(x, middle, width + line, line),
                ] {
                    frame
                        .quads
                        .push(Quad::new(rect.intersect(&text_area), color));
                }
            }
        }
    }

    /// Numéros de ligne et marqueurs.
    fn draw_gutter<'a>(&'a self, frame: &mut Layer<'a>, theme: &Theme) {
        let gutter = Rect::new(
            self.bounds.x,
            self.bounds.y,
            self.gutter_width().min(self.bounds.width),
            self.bounds.height,
        );
        let right = gutter.right() - (NUMBER_GAP * self.scale).round();
        for row in self.visible.clone() {
            // Le numéro, sur la première rangée de chaque ligne.
            let line = self.line_of_row(row);
            if row != self.first_row(line) {
                continue;
            }
            let Some(number) = self.gutter.numbers.get(&line) else {
                continue;
            };
            frame.texts.push(TextItem {
                buffer: &number.buffer,
                left: (right - number.width).round(),
                top: self.line_top(row),
                clip: gutter,
                color: if line == self.cursor_line {
                    theme.line_number_active
                } else {
                    theme.line_number
                },
            });
        }
        // Pli : un carré dans la colonne des marqueurs, sur la ligne d'en-tête.
        let lane = self.marker_lane();
        let size = (lane * 0.5).round().max(2.0);
        for row in self.visible.clone() {
            let line = self.line_of_row(row);
            if row == self.first_row(line) && self.is_fold_header(line) {
                let rect = Rect::new(
                    (gutter.x + (lane - size) / 2.0).round(),
                    (self.line_top(row) + (self.line_height() - size) / 2.0).round(),
                    size,
                    size,
                );
                frame
                    .quads
                    .push(Quad::new(rect.intersect(&gutter), theme.accent));
            }
        }
        let width = (3.0 * self.scale).round().max(1.0);
        // Changements Git : au bord gauche, à côté des diagnostics (centrés dans la colonne).
        if !self.git_marks.is_empty() {
            let deleted = (self.line_height() * 0.2).round().max(2.0);
            for row in self.visible.clone() {
                let line = self.line_of_row(row);
                for mark in &self.git_marks {
                    let rect = if mark.lines.contains(&line) {
                        Rect::new(gutter.x, self.line_top(row), width, self.line_height())
                    } else if mark.lines.is_empty()
                        && mark.lines.start == line
                        && row == self.first_row(line)
                    {
                        Rect::new(
                            gutter.x,
                            self.line_top(row) - deleted / 2.0,
                            (lane * 0.6).round(),
                            deleted,
                        )
                    } else {
                        continue;
                    };
                    frame
                        .quads
                        .push(Quad::new(rect.intersect(&gutter), mark.color));
                }
            }
        }
        for marker in self
            .markers
            .iter()
            .filter(|m| self.visible.contains(&self.first_row(m.line)))
        {
            let rect = Rect::new(
                (gutter.x + (lane - width) / 2.0).round(),
                self.line_top(self.first_row(marker.line)),
                width,
                self.line_height(),
            );
            frame
                .quads
                .push(Quad::new(rect.intersect(&gutter), marker.color));
        }
        // Points d'arrêt : une pastille (croix épaisse arrondie aux coins), par-dessus.
        for mark in self
            .breakpoints
            .iter()
            .filter(|m| self.visible.contains(&self.first_row(m.line)))
        {
            let full = (lane * 0.75).round().max(4.0);
            let size = if mark.filled {
                full
            } else {
                (full * 0.6).round().max(3.0)
            };
            let cx = gutter.x + lane / 2.0;
            let cy = self.line_top(self.first_row(mark.line)) + self.line_height() / 2.0;
            let inset = (size * 0.25).round();
            for (w, h) in [(size, size - 2.0 * inset), (size - 2.0 * inset, size)] {
                let rect = Rect::new((cx - w / 2.0).round(), (cy - h / 2.0).round(), w, h);
                frame
                    .quads
                    .push(Quad::new(rect.intersect(&gutter), mark.color));
            }
        }
    }

    /// Rectangle du curseur à la position `offset`, s'il est sur une ligne préparée.
    /// Rectangle du caractère à la position `offset`, s'il est affiché (pour placer une
    /// infobulle).
    pub fn offset_rect(&self, buffer: &impl TextBuffer, offset: usize) -> Option<Rect> {
        self.cursor_rect(buffer, offset, 1.0)
    }

    fn cursor_rect(&self, buffer: &impl TextBuffer, offset: usize, width: f32) -> Option<Rect> {
        let line = self.row_of_offset(buffer, offset);
        let cached = self.lines.get(&line)?;
        let index = offset.saturating_sub(cached.start);
        let x = match (cached.preedit, &self.preedit) {
            // Curseur principal pendant une composition : à la position indiquée par l'IME.
            (Some((at, len)), Some(composing)) if index == at => {
                let start = cached.preedit_start().map_or(at, |(s, _)| s);
                x_at(
                    &cached.buffer,
                    start + composing.cursor.unwrap_or(len).min(len),
                )
            }
            _ => cached.x(index),
        };
        Some(Rect::new(
            (self.text_left() + x - width / 2.0).round(),
            self.line_top(line),
            width,
            self.line_height(),
        ))
    }

    /// Position dans le document sous le point (`x`, `y`) de la fenêtre, en pixels physiques :
    /// la limite de caractère la plus proche. Au-dessus du texte : début du document ; en
    /// dessous : fin. Sur une ligne non préparée (hors de la vue, pendant un glisser), le début
    /// ou la fin de la ligne selon qu'elle est au-dessus ou en dessous.
    pub fn offset_at(&self, x: f32, y: f32, buffer: &impl TextBuffer) -> usize {
        let line_height = self.line_height().max(1.0);
        let row = ((y - self.bounds.y - self.padding() + self.scroll_y()) / line_height).floor();
        if row < 0.0 {
            return 0;
        }
        let row = row as usize;
        if row >= self.row_count() {
            return buffer.len_bytes();
        }
        let Some(cached) = self.lines.get(&row) else {
            let range = buffer
                .line_content_range(self.line_of_row(row))
                .unwrap_or(0..0);
            return if row < self.visible.start {
                range.start
            } else {
                range.end
            };
        };
        let index = cached.content_index(index_at(&cached.buffer, x - self.text_left()));
        cached.start + index.min(cached.len)
    }

    /// Ligne dont le pli se bascule par un clic au point (`x`, `y`) : dans la colonne des
    /// marqueurs de la gouttière, ou sur le « … » d'un pli. `None` ailleurs.
    pub fn fold_line_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.bounds.contains(x, y) {
            return None;
        }
        let row =
            (y - self.bounds.y - self.padding() + self.scroll_y()) / self.line_height().max(1.0);
        if row < 0.0 || row as usize >= self.row_count() {
            return None;
        }
        let row = row as usize;
        let line = self.line_of_row(row);
        let foldable = self
            .colored
            .as_ref()
            .is_some_and(|c| c.foldable.binary_search(&line).is_ok());
        if x < self.bounds.x + self.marker_lane()
            && row == self.first_row(line)
            && (foldable || self.is_fold_header(line))
        {
            return Some(line);
        }
        let ellipsis = self.ellipsis_rect(row)?;
        ellipsis.contains(x, y).then_some(line)
    }

    /// Zone du « … » après la rangée `row`, si elle finit l'en-tête d'un pli.
    fn ellipsis_rect(&self, row: usize) -> Option<Rect> {
        let cached = self.lines.get(&row)?;
        if !cached.last || !self.is_fold_header(cached.line) {
            return None;
        }
        let ellipsis = self.ellipsis.as_ref()?;
        let gap = (4.0 * self.scale).round();
        let left = self.text_left() + cached.x(cached.len) + gap;
        let width = x_at(ellipsis, ELLIPSIS.len()) + 2.0 * gap;
        Some(Rect::new(
            left,
            self.line_top(row),
            width,
            self.line_height(),
        ))
    }

    /// Forme du pointeur au point (`x`, `y`) de la fenêtre.
    pub fn pointer_at(&self, x: f32, y: f32) -> Pointer {
        if self.text_area().contains(x, y) {
            Pointer::Text
        } else {
            Pointer::Default
        }
    }

    /// Position du curseur principal dans la fenêtre (pour placer la fenêtre de l'IME), si sa
    /// ligne est préparée.
    pub fn primary_cursor_rect(&self, document: &Document) -> Option<Rect> {
        let head = self.selections(document).primary().head;
        self.cursor_rect(document.buffer(), head, 1.0)
    }
}

/// Position (en octets) de la limite de glyphe la plus proche de l'abscisse `x`, mesurée depuis
/// le bord gauche du texte.
fn index_at(buffer: &Buffer, x: f32) -> usize {
    let mut end = 0;
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            if x < glyph.x + glyph.w / 2.0 {
                return glyph.start;
            }
            end = end.max(glyph.end);
        }
    }
    end
}

/// Abscisse, depuis le bord gauche du texte, de la position `index` (en octets) d'une ligne mise
/// en forme. Au milieu d'une ligature, la position est interpolée.
fn x_at(buffer: &Buffer, index: usize) -> f32 {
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

/// Empreinte d'une rangée : son texte et ses couleurs.
fn hash_line(text: &str, colors: &[(Range<usize>, Option<cupride_render::Color>)]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    for (range, color) in colors {
        range.hash(&mut hasher);
        color.map(|c| (c.r, c.g, c.b, c.a)).hash(&mut hasher);
    }
    hasher.finish()
}

/// Couleur du thème pour la catégorie `highlight`.
fn syntax_color(colors: &SyntaxColors, highlight: Highlight) -> cupride_render::Color {
    match highlight {
        Highlight::Comment => colors.comment,
        Highlight::Keyword => colors.keyword,
        Highlight::String => colors.string,
        Highlight::Number => colors.number,
        Highlight::Constant => colors.constant,
        Highlight::Function => colors.function,
        Highlight::Type => colors.r#type,
        Highlight::Variable => colors.variable,
        Highlight::Operator => colors.operator,
        Highlight::Punctuation => colors.punctuation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cupride_core::text::{Selection, Selections};

    fn view(height: f32) -> EditorView {
        let mut view = EditorView::new(ViewSettings::default(), 2.0);
        view.set_bounds(Rect::new(0.0, 0.0, 800.0, height));
        view
    }

    #[test]
    fn seules_les_lignes_visibles_sont_mises_en_forme() {
        let mut text = TextSystem::new();
        let document = Document::from_text(&"une ligne de code\n".repeat(100_000));
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        let visible = view.visible_lines();
        // 14 px × 1,4 × 2 = 39 px par ligne : environ 16 lignes dans 600 px.
        assert_eq!(view.line_height(), 39.0);
        assert_eq!(visible, 0..17);
        assert_eq!(view.cached_lines(), 17);
        let frame = view.frame(&Theme::default(), &document, true);
        assert_eq!(
            frame.layers[0].texts.len(),
            2 * 17,
            "17 lignes et leurs 17 numéros"
        );
    }

    #[test]
    fn lignes_reutilisees_tant_qu_elles_ne_changent_pas() {
        let mut text = TextSystem::new();
        let mut document = Document::from_text("a\nb\nc");
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        let before = view.lines[&1].buffer.lines[0].text().to_owned();
        assert_eq!(before, "b");
        document
            .transact(cupride_core::text::EditKind::Insert, |b, tx| {
                tx.apply(b, cupride_core::text::Edit::insert(2, "x"))
            })
            .unwrap();
        view.prepare(&mut text, &document);
        assert_eq!(view.lines[&1].buffer.lines[0].text(), "xb");
        assert_eq!(
            view.lines[&2].start, 5,
            "début de ligne décalé par l'insertion"
        );
        assert_eq!(view.visible_lines(), 0..3);
    }

    #[test]
    fn changer_la_police_vide_le_cache() {
        let mut text = TextSystem::new();
        let document = Document::from_text("a\nb");
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        assert_eq!(view.cached_lines(), 2);
        view.set_settings(ViewSettings {
            highlight_current_line: false,
            ..ViewSettings::default()
        });
        assert_eq!(
            view.cached_lines(),
            2,
            "pas de remise en forme sans changement de police"
        );
        view.set_settings(ViewSettings {
            font_size: 20.0,
            ..ViewSettings::default()
        });
        assert_eq!(view.cached_lines(), 0);
        view.set_scale(1.0);
        view.prepare(&mut text, &document);
        assert_eq!(view.line_height(), 28.0);
    }

    #[test]
    fn curseurs_et_selections_multiples() {
        let mut text = TextSystem::new();
        let mut document = Document::from_text("abcd\nefgh\nijkl");
        // Une sélection sur deux lignes, et un curseur seul sur la troisième.
        let mut selections = Selections::single(Selection::new(2, 7));
        selections.push(Selection::cursor(12));
        document.set_selections(selections);
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        let theme = Theme::default();

        let frame = view.frame(&theme, &document, true);
        let selection: Vec<&Quad> = frame.layers[0]
            .quads
            .iter()
            .filter(|q| q.color == theme.selection)
            .collect();
        assert_eq!(selection.len(), 2, "un rectangle par ligne sélectionnée");
        let (first, second) = (selection[0].rect, selection[1].rect);
        assert!(first.x > view.text_left(), "commence après « ab »");
        assert!(first.width > 0.0 && second.width > 0.0);
        assert_eq!(
            second.x,
            view.text_left(),
            "deuxième ligne depuis son début"
        );
        assert_eq!(second.y - first.y, view.line_height());

        assert_eq!(
            frame.layers[0].overlays.len(),
            2,
            "un curseur par sélection"
        );
        assert!(
            frame.layers[0]
                .overlays
                .iter()
                .all(|q| q.color == theme.cursor)
        );
        let current: Vec<&Quad> = frame.layers[0]
            .quads
            .iter()
            .filter(|q| q.color == theme.current_line)
            .collect();
        assert_eq!(current.len(), 1);
        // Le curseur ajouté est devenu la sélection principale : sa ligne est surlignée.
        assert_eq!(current[0].rect.y, first.y + 2.0 * view.line_height());

        // Curseurs éteints (clignotement) ; ligne courante désactivée.
        view.set_settings(ViewSettings {
            highlight_current_line: false,
            ..ViewSettings::default()
        });
        let frame = view.frame(&theme, &document, false);
        assert!(frame.layers[0].overlays.is_empty());
        assert!(
            frame.layers[0]
                .quads
                .iter()
                .all(|q| q.color != theme.current_line)
        );
    }

    #[test]
    fn abscisse_des_positions() {
        let mut text = TextSystem::new();
        let document = Document::from_text("abc");
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        let buffer = &view.lines[&0].buffer;
        let (x0, x1, x3) = (x_at(buffer, 0), x_at(buffer, 1), x_at(buffer, 3));
        assert_eq!(x0, 0.0);
        assert!(x1 > 0.0);
        // Police à chasse fixe : trois caractères font trois fois la largeur d'un.
        assert!((x3 - 3.0 * x1).abs() < 0.5, "{x1} {x3}");
        assert_eq!(x_at(buffer, 99), x3, "au-delà de la fin : fin de ligne");
    }

    #[test]
    fn defilement_change_les_lignes_visibles() {
        let mut text = TextSystem::new();
        let document = Document::from_text(&"ligne\n".repeat(1_000));
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        let now = Instant::now();
        // Pavé tactile : immédiat.
        view.scroll_by(0.0, 39.0 * 100.0, false, now);
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 99);
        assert_eq!(view.cached_lines(), view.visible_lines().len());
        // Molette : animée, la position finale est atteinte après la durée de l'animation.
        view.scroll_by(0.0, -39.0 * 50.0, true, now);
        assert!(view.is_scrolling());
        assert!(view.tick(now + crate::scroll::SCROLL_DURATION / 2));
        assert!(!view.tick(now + crate::scroll::SCROLL_DURATION));
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 49);
        // Bornes : ni avant le début, ni après la dernière ligne en haut de la vue.
        view.scroll_by(0.0, -1e9, false, now);
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 0);
        view.scroll_by(0.0, 1e9, false, now);
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 999);
    }

    #[test]
    fn la_vue_suit_le_curseur() {
        let mut text = TextSystem::new();
        let long = "x".repeat(400);
        let mut document = Document::from_text(&format!("{}{long}\nfin", "ligne\n".repeat(500)));
        let mut view = view(600.0);
        view.prepare(&mut text, &document);

        // Curseur en fin de la longue ligne 500 : la vue descend et défile vers la droite.
        let head = 500 * 6 + 400;
        document.set_selections(Selections::cursor(head));
        view.follow_cursor();
        view.prepare(&mut text, &document);
        assert!(view.visible_lines().contains(&500));
        let cursor = view.primary_cursor_rect(&document).unwrap();
        assert!(cursor.y >= 0.0 && cursor.bottom() <= 600.0, "{cursor:?}");
        assert!(cursor.x > 0.0 && cursor.right() <= 800.0, "{cursor:?}");
        assert!(view.scroll_x() > 0.0);

        // Retour au début du document : la vue remonte et revient à gauche.
        document.set_selections(Selections::cursor(0));
        view.follow_cursor();
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 0);
        assert_eq!(view.scroll_x(), 0.0);

        // Sans demande de suivi, défiler ne ramène pas au curseur.
        view.scroll_by(0.0, 39.0 * 200.0, false, Instant::now());
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 199);
    }

    #[test]
    fn texte_en_composition_affiche_au_curseur() {
        let mut text = TextSystem::new();
        let mut document = Document::from_text("ab");
        document.set_selections(Selections::cursor(1));
        let mut view = view(600.0);
        let theme = Theme::default();
        view.prepare(&mut text, &document);
        let before = view.primary_cursor_rect(&document).unwrap().x;

        view.set_preedit(Some(Preedit {
            text: "日本".to_owned(),
            cursor: Some(3),
        }));
        view.prepare(&mut text, &document);
        assert_eq!(
            view.lines[&0].buffer.lines[0].text(),
            "a日本b",
            "affiché, pas inséré"
        );
        assert_eq!(document.buffer().to_string(), "ab");
        let during = view.primary_cursor_rect(&document).unwrap().x;
        assert!(during > before, "curseur après « 日 »");
        let frame = view.frame(&theme, &document, false);
        assert_eq!(
            frame.layers[0].overlays.len(),
            1,
            "soulignement de la composition"
        );
        let underline = frame.layers[0].overlays[0].rect;
        assert!(underline.x <= before + 1.0 && underline.right() > during);

        view.set_preedit(None);
        view.prepare(&mut text, &document);
        assert_eq!(view.lines[&0].buffer.lines[0].text(), "ab");
        assert_eq!(view.primary_cursor_rect(&document).unwrap().x, before);
    }

    #[test]
    fn position_sous_la_souris() {
        let mut text = TextSystem::new();
        let document = Document::from_text("abcd\nef\n");
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        let buffer = document.buffer();
        let left = view.text_left();
        let top = view.line_top(0);
        let char_width = view.lines[&0].x(1);
        let lh = view.line_height();
        let at = |x: f32, y: f32| view.offset_at(x, y, buffer);
        assert_eq!(
            at(left - 5.0, top + 1.0),
            0,
            "à gauche du texte : début de ligne"
        );
        assert_eq!(at(left + 0.4 * char_width, top + 1.0), 0);
        assert_eq!(
            at(left + 0.6 * char_width, top + 1.0),
            1,
            "limite la plus proche"
        );
        assert_eq!(at(left + 2.6 * char_width, top + lh - 1.0), 3);
        assert_eq!(
            at(left + 50.0 * char_width, top + 1.0),
            4,
            "après la fin : fin de ligne"
        );
        assert_eq!(
            at(left + 1.2 * char_width, top + lh + 1.0),
            6,
            "deuxième ligne"
        );
        assert_eq!(at(left, -100.0), 0, "au-dessus : début");
        assert_eq!(at(left, 10_000.0), 8, "en dessous : fin");
        assert_eq!(view.pointer_at(left + 10.0, 10.0), Pointer::Text);
        assert_eq!(view.pointer_at(10.0, 10.0), Pointer::Default, "gouttière");
        assert_eq!(view.pointer_at(left + 10.0, 900.0), Pointer::Default);
        assert_eq!(
            at(5.0, top + lh + 1.0),
            5,
            "clic dans la gouttière : début de ligne"
        );
    }

    #[test]
    fn gouttiere_numeros_et_marqueurs() {
        let mut text = TextSystem::new();
        let mut document = Document::from_text(&"x\n".repeat(1_500));
        document.set_selections(Selections::cursor(2 * 2));
        let theme = Theme::default();
        let mut view = view(600.0);
        view.set_markers(vec![GutterMarker {
            line: 2,
            color: cupride_render::Color::rgb(0xff, 0, 0),
        }]);
        view.prepare(&mut text, &document);
        let label = |view: &EditorView, line: usize| view.gutter.numbers[&line].label.clone();
        assert_eq!(label(&view, 0), "1");
        assert_eq!(label(&view, 4), "5");
        // 1 501 lignes : quatre chiffres réservés, le texte commence après la gouttière.
        let digit = view.gutter.digit_width;
        assert!(digit > 0.0);
        assert!(view.gutter_width() >= 4.0 * digit);
        assert!(view.text_left() > view.gutter_width());

        let frame = view.frame(&theme, &document, false);
        let numbers: Vec<_> = frame.layers[0]
            .texts
            .iter()
            .filter(|t| t.color == theme.line_number || t.color == theme.line_number_active)
            .collect();
        assert_eq!(numbers.len(), view.visible_lines().len());
        let active: Vec<_> = numbers
            .iter()
            .filter(|t| t.color == theme.line_number_active)
            .collect();
        assert_eq!(
            active.len(),
            1,
            "numéro de la ligne du curseur mis en valeur"
        );
        // Alignés à droite : « 10 » commence plus à gauche que « 9 ».
        let left_of = |line: usize| {
            numbers
                .iter()
                .find(|t| t.top == view.line_top(line))
                .unwrap()
                .left
        };
        assert!(left_of(9) < left_of(8));
        let marker = frame.layers[0]
            .quads
            .iter()
            .find(|q| q.color.r == 0xff && q.color.g == 0)
            .unwrap();
        assert!(marker.rect.right() <= view.marker_lane());
        assert_eq!(marker.rect.y, view.line_top(2));

        // Relatifs : distance au curseur (ligne 2), numéro réel sur sa ligne.
        view.set_settings(ViewSettings {
            line_numbers: LineNumbers::Relative,
            ..ViewSettings::default()
        });
        view.prepare(&mut text, &document);
        assert_eq!(label(&view, 0), "2");
        assert_eq!(label(&view, 2), "3");
        assert_eq!(label(&view, 7), "5");

        // Sans numéros : la colonne des marqueurs reste réservée.
        view.set_settings(ViewSettings {
            line_numbers: LineNumbers::Off,
            ..ViewSettings::default()
        });
        view.prepare(&mut text, &document);
        assert!(view.gutter.numbers.is_empty());
        assert_eq!(view.gutter_width(), view.marker_lane());
    }

    #[test]
    fn zoom_a_chaud() {
        let mut text = TextSystem::new();
        let document = Document::from_text(&"ligne\n".repeat(1_000));
        let mut view = view(600.0);
        view.prepare(&mut text, &document);
        view.scroll_by(0.0, 39.0 * 100.0, false, Instant::now());
        view.prepare(&mut text, &document);
        assert_eq!(view.visible_lines().start, 99);
        let width = view.lines[&100].x(5);

        // Zoom ×1,5 sur l'écran ×2 : tout grandit, le haut de la vue reste sur le même texte.
        view.set_scale(3.0);
        view.prepare(&mut text, &document);
        assert_eq!(view.line_height(), (14.0_f32 * 1.4 * 3.0).round());
        assert_eq!(view.visible_lines().start, 99);
        let zoomed = view.lines[&100].x(5);
        assert!((zoomed / width - 1.5).abs() < 0.05, "{width} → {zoomed}");
    }

    #[test]
    fn coloration_des_lignes_visibles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        let body: String = (0..200).map(|i| format!("    let v{i} = {i};\n")).collect();
        std::fs::write(&path, format!("fn main() {{\n{body}}}\n")).unwrap();
        let mut document = Document::open(&path).unwrap();
        document.start_syntax();
        let mut text = TextSystem::new();
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 400.0, 200.0));
        view.prepare(&mut text, &document);
        // Seules les lignes visibles sont colorées.
        let colored = view.colored.as_ref().expect("coloration");
        let visible_end = document
            .buffer()
            .line_to_byte(view.visible_lines().end)
            .unwrap();
        assert!(colored.spans.iter().all(|(r, _)| r.end <= visible_end));
        assert!(colored.key.2.iter().all(|r| r.end <= visible_end));
        // « fn » a la couleur des mots-clés.
        let keyword = Theme::default().syntax.keyword;
        let glyph = view.lines[&0]
            .buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter())
            .next()
            .unwrap()
            .color_opt
            .expect("couleur du mot-clé");
        assert_eq!(
            (glyph.r(), glyph.g(), glyph.b()),
            (keyword.r, keyword.g, keyword.b)
        );
        // Changer de thème remet les lignes en forme.
        let mut colors = Theme::default().syntax;
        colors.keyword = cupride_render::Color::from_hex("#00ff00").unwrap();
        view.set_syntax_colors(&colors);
        assert_eq!(view.cached_lines(), 0);
    }

    #[test]
    fn parentheses_correspondantes_surlignees() {
        let mut text = TextSystem::new();
        let mut document = Document::from_text("f(a, (b))\n");
        document.set_selections(Selections::cursor(1));
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 400.0, 200.0));
        view.prepare(&mut text, &document);
        assert_eq!(view.brackets, Some((1, 8)));
        let theme = Theme::default();
        let frame = view.frame(&theme, &document, false);
        let marks = frame.layers[0]
            .quads
            .iter()
            .filter(|q| q.color == theme.bracket_match())
            .count();
        assert_eq!(marks, 2);
        document.set_selections(Selections::cursor(3));
        view.prepare(&mut text, &document);
        assert_eq!(view.brackets, None);
    }

    #[test]
    fn lignes_repliees() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        let body: String = (0..50).map(|i| format!("    let v{i} = {i};\n")).collect();
        std::fs::write(
            &path,
            format!("fn a() {{\n{body}}}\nfn b() {{\n    x();\n}}\n"),
        )
        .unwrap();
        let mut editor = cupride_core::Editor::new();
        editor.open(&path).unwrap();
        editor.execute("fold close --line 1").unwrap();
        let document = editor.active_document().unwrap();
        assert_eq!(
            document.hidden_lines(),
            std::iter::once(1..51).collect::<Vec<_>>()
        );
        let mut text = TextSystem::new();
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 400.0, 400.0));
        view.prepare(&mut text, document);
        assert_eq!(view.row_count(), 6, "56 lignes, dont 50 masquées");
        assert_eq!(view.line_of_row(0), 0);
        assert_eq!(view.line_of_row(1), 51, "la ligne de l'accolade fermante");
        assert_eq!(view.line_of_row(2), 52);
        assert_eq!(view.first_row(52), 2);
        assert_eq!(view.first_row(20), 1, "ligne masquée : rangée de la suite");
        assert_eq!(view.visible_line_list(), [0, 51, 52, 53, 54, 55]);
        // Les numéros sont ceux des lignes réelles.
        assert!(view.gutter.numbers.contains_key(&52));
        assert!(!view.gutter.numbers.contains_key(&20));
        // Clic sur le « … » ou le marqueur : la ligne d'en-tête.
        let rect = view.ellipsis_rect(0).expect("« … » après l'en-tête");
        assert_eq!(view.fold_line_at(rect.x + 1.0, rect.y + 1.0), Some(0));
        assert_eq!(
            view.fold_line_at(1.0, view.line_top(2) + 1.0),
            Some(52),
            "bloc repliable"
        );
        assert_eq!(
            view.fold_line_at(1.0, view.line_top(1) + 1.0),
            None,
            "accolade fermante : rien"
        );
        // Ailleurs dans la colonne des marqueurs : un point d'arrêt ; sur les numéros : rien.
        assert_eq!(view.gutter_line_at(1.0, view.line_top(1) + 1.0), Some(51));
        assert_eq!(
            view.gutter_line_at(1.0, view.line_top(2) + 1.0),
            None,
            "pli"
        );
        assert_eq!(
            view.gutter_line_at(view.gutter_width() - 2.0, view.line_top(1) + 1.0),
            None
        );
        view.set_breakpoints(vec![crate::gutter::BreakpointMark {
            line: 51,
            color: Theme::default().error,
            filled: true,
        }]);
        let frame = view.frame(&Theme::default(), document, false);
        assert!(
            frame.layers[0]
                .quads
                .iter()
                .any(|q| q.color == Theme::default().error)
        );
        // Marqueur dans la gouttière, « … » dans le texte.
        let theme = Theme::default();
        let frame = view.frame(&theme, document, false);
        assert!(
            frame.layers[0]
                .quads
                .iter()
                .any(|q| q.color == theme.accent)
        );
    }

    #[test]
    fn ligne_d_execution_surlignee() {
        let mut text = TextSystem::new();
        let document = Document::from_text("a\nb\nc\n");
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 400.0, 200.0));
        view.prepare(&mut text, &document);
        let color = Color::rgba(200, 150, 0, 70);
        let theme = Theme::default();
        let count = |view: &EditorView| {
            view.frame(&theme, &document, false).layers[0]
                .quads
                .iter()
                .filter(|q| q.color == color)
                .count()
        };
        assert_eq!(count(&view), 0);
        view.set_execution_line(Some((1, color)));
        assert_eq!(count(&view), 1);
    }

    #[test]
    fn indices_dans_le_texte() {
        let mut text = TextSystem::new();
        let mut document = Document::from_text("let x = f(1, 2);\n");
        document.set_inlay_hints(vec![(5, ": i32".to_owned()), (10, "a: ".to_owned())]);
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 400.0, 200.0));
        view.prepare(&mut text, &document);
        let cached = &view.lines[&0];
        let shown = cached
            .buffer
            .lines
            .first()
            .map(|l| l.text().to_owned())
            .unwrap();
        assert_eq!(shown, "let x: i32 = f(a: 1, 2);");
        // Le curseur après « x » reste avant l'indice ; le caractère suivant est après.
        assert_eq!(cached.shaped(5), 5);
        assert_eq!(cached.shaped(6), 11);
        assert!(cached.x(6) > cached.x(5) + 4.0 * view.column_width);
        // Un clic sur un indice place le curseur à sa position.
        assert_eq!(cached.content_index(8), 5);
        assert_eq!(cached.content_index(17), 10, "dans « a: »");
        assert_eq!(cached.content_index(18), 10, "« 1 » après l'indice");
        assert!(cached.is_inserted(7) && !cached.is_inserted(4));
        // Couleur des indices : celle des commentaires.
        let comment = Theme::default().syntax.comment;
        let glyph = cached
            .buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter())
            .find(|g| g.start == 7)
            .and_then(|g| g.color_opt)
            .expect("couleur de l'indice");
        assert_eq!(
            (glyph.r(), glyph.g(), glyph.b()),
            (comment.r, comment.g, comment.b)
        );
    }

    #[test]
    fn couleurs_avec_texte_en_composition() {
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        let keyword = Theme::default().syntax.keyword;
        view.colored = Some(Colored {
            key: (0, 0, std::iter::once(0..10).collect()),
            spans: vec![(2..6, Highlight::Keyword)],
            foldable: Vec::new(),
        });
        // Rangée « 0123456789 », texte en composition de 3 octets inséré en 4.
        let runs = view.row_colors(0, 10, &[(4, 3, None)]);
        assert_eq!(
            runs,
            [
                (0..2, None),
                (2..4, Some(keyword)),
                (4..7, None),
                (7..9, Some(keyword)),
                (9..13, None),
            ]
        );
        view.colored = None;
        assert_eq!(view.row_colors(5, 4, &[]), [(0..4, None)]);
    }

    #[test]
    fn retour_a_la_ligne() {
        let mut text = TextSystem::new();
        let long = "mot ".repeat(60);
        let document = Document::from_text(&format!("{long}\ncourt\n"));
        let mut view = EditorView::new(ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 300.0, 600.0));
        view.set_display(DisplayOptions {
            wrap: true,
            ..DisplayOptions::default()
        });
        view.prepare(&mut text, &document);
        assert!(view.is_wrapping());
        let rows = view.row_count();
        assert!(
            rows > 3,
            "la longue ligne occupe plusieurs rangées : {rows}"
        );
        let second = view.first_row(1);
        assert!(second > 1);
        assert_eq!(view.line_of_row(second), 1);
        assert_eq!(view.visible_lines().end, rows, "tout tient dans la hauteur");
        // Pas de défilement horizontal.
        assert_eq!(view.max_scroll()[0], 0.0);
        // Un clic sur la deuxième rangée tombe dans la première ligne, plus loin.
        let y = view.line_top(1) + 2.0;
        let offset = view.offset_at(view.text_left() + 1.0, y, document.buffer());
        assert!(offset > 0 && offset < long.len(), "{offset}");
        // Le curseur à la fin d'un morceau s'affiche au début du suivant.
        let cached = &view.lines[&0];
        let boundary = cached.start + cached.len;
        assert_eq!(view.row_of_offset(document.buffer(), boundary), 1);
        // Numéro de ligne sur la première rangée de chaque ligne seulement.
        let frame = view.frame(&Theme::default(), &document, false);
        let numbers = frame.layers[0].texts.len() - rows;
        assert_eq!(numbers, 3, "trois lignes, trois numéros");
        // Sans retour à la ligne : une rangée par ligne.
        view.set_display(DisplayOptions::default());
        view.prepare(&mut text, &document);
        assert_eq!(view.row_count(), 3);
    }

    #[test]
    fn espaces_fins_de_ligne_et_regles() {
        let mut text = TextSystem::new();
        let document = Document::from_text("a b\tc\nd");
        let mut view = view(600.0);
        let quads = |view: &mut EditorView, text: &mut TextSystem| {
            view.prepare(text, &document);
            view.frame(&Theme::default(), &document, false).layers[0]
                .quads
                .len()
        };
        let plain = quads(&mut view, &mut text);
        view.set_display(DisplayOptions {
            whitespace: true,
            ..DisplayOptions::default()
        });
        assert_eq!(
            quads(&mut view, &mut text),
            plain + 2,
            "une espace, une tabulation"
        );
        view.set_display(DisplayOptions {
            line_endings: true,
            rulers: vec![80, 100],
            ..DisplayOptions::default()
        });
        assert_eq!(
            quads(&mut view, &mut text),
            plain + 2 * 2 + 2,
            "deux fins de ligne, deux règles"
        );
    }
}
