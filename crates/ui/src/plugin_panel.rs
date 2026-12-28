//! Panneaux fournis par les plugins : lignes de texte stylées, que le plugin remplit, et dont il
//! reçoit la ligne choisie.
//!
//! Le contenu est tenu par [`PluginPanels`], partagé par les vues de toutes les fenêtres : un
//! panneau déplacé dans une autre fenêtre garde son contenu. La vue y dépose aussi ce que
//! l'application doit transmettre au plugin (panneau ouvert, ligne choisie).

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Instant;

use cupride_core::keymap::{Key, KeyCombo, NamedKey};
use cupride_core::layout::PanelId;
use cupride_render::text::{Buffer, Shaping, Wrap, cosmic_text};
use cupride_render::{Color, Layer, Quad, Rect, TextItem, TextSystem};

use crate::editor_view::{Pointer, ViewSettings};
use crate::label::attrs;
use crate::panels::{PanelContext, PanelView, ViewAction};
use crate::style::Style;
use crate::theme::Theme;

/// Couleur d'un morceau de texte : un rôle du thème.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelColor {
    /// Texte.
    Foreground,
    /// Texte secondaire.
    Muted,
    /// Accent.
    Accent,
    /// Information.
    Info,
    /// Avertissement.
    Warning,
    /// Erreur.
    Error,
}

impl PanelColor {
    fn resolve(self, theme: &Theme) -> Color {
        match self {
            Self::Foreground => theme.foreground,
            Self::Muted => theme.muted,
            Self::Accent => theme.accent,
            Self::Info => theme.info,
            Self::Warning => theme.warning,
            Self::Error => theme.error,
        }
    }
}

/// Morceau de texte.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PanelSpan {
    /// Texte.
    pub text: String,
    /// Couleur ; `None` : celle du texte.
    pub color: Option<PanelColor>,
    /// Gras.
    pub bold: bool,
    /// Italique.
    pub italic: bool,
}

/// Ligne d'un panneau de plugin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PanelLine {
    /// Morceaux.
    pub spans: Vec<PanelSpan>,
    /// Valeur rendue au plugin quand la ligne est choisie ; `None` : pas sélectionnable.
    pub value: Option<String>,
    /// Retrait, en niveaux.
    pub indent: u32,
}

/// Contenu et demandes des panneaux de plugins.
#[derive(Debug, Default)]
pub struct PluginPanels {
    /// Contenu de chaque panneau, et sa génération (change à chaque remplacement).
    contents: HashMap<PanelId, (u64, Vec<PanelLine>)>,
    /// Titres donnés par les plugins.
    titles: HashMap<PanelId, String>,
    /// Titre par défaut de chaque type (`<plugin>.<nom>`), du manifeste.
    kind_titles: HashMap<String, String>,
    /// Touches que chaque type transmet au plugin (`left`, `f2`…).
    kind_keys: HashMap<String, Vec<String>>,
    /// Ligne à choisir dans un panneau (valeur), demandée par le plugin.
    selections: HashMap<PanelId, String>,
    /// À transmettre aux plugins : touches (panneau, type, touche, valeur de la ligne).
    keys: Vec<(PanelId, String, String, Option<String>)>,
    /// Panneaux déjà signalés ouverts.
    known: BTreeSet<PanelId>,
    /// À transmettre aux plugins : panneaux ouverts (panneau, type).
    opened: Vec<(PanelId, String)>,
    /// À transmettre aux plugins : lignes choisies (panneau, type, valeur).
    activated: Vec<(PanelId, String, String)>,
    generation: u64,
}

/// Panneaux de plugins partagés par les vues et l'application.
pub type SharedPluginPanels = Rc<RefCell<PluginPanels>>;

impl PluginPanels {
    /// Partagé.
    pub fn shared() -> SharedPluginPanels {
        Rc::new(RefCell::new(Self::default()))
    }

    /// Titre par défaut des panneaux du type `kind`.
    pub fn set_kind_title(&mut self, kind: &str, title: &str) {
        self.kind_titles.insert(kind.to_owned(), title.to_owned());
    }

    /// Touches que les panneaux du type `kind` transmettent au plugin.
    pub fn set_kind_keys(&mut self, kind: &str, keys: Vec<String>) {
        self.kind_keys.insert(kind.to_owned(), keys);
    }

    /// Choisit la ligne de valeur `value` du panneau `panel` (au prochain dessin).
    pub fn select(&mut self, panel: PanelId, value: String) {
        self.selections.insert(panel, value);
    }

    /// Touches tapées depuis le dernier appel, à transmettre aux plugins.
    pub fn take_keys(&mut self) -> Vec<(PanelId, String, String, Option<String>)> {
        std::mem::take(&mut self.keys)
    }

    /// Le type `kind` est-il un type de panneau de plugin connu ?
    pub fn is_kind(&self, kind: &str) -> bool {
        self.kind_titles.contains_key(kind)
    }

    /// Remplace le contenu du panneau `panel`.
    pub fn set_content(&mut self, panel: PanelId, lines: Vec<PanelLine>) {
        self.generation += 1;
        self.contents.insert(panel, (self.generation, lines));
    }

    /// Change le titre du panneau `panel`.
    pub fn set_title(&mut self, panel: PanelId, title: String) {
        self.titles.insert(panel, title);
    }

    /// Panneaux ouverts depuis le dernier appel, à signaler aux plugins.
    pub fn take_opened(&mut self) -> Vec<(PanelId, String)> {
        std::mem::take(&mut self.opened)
    }

    /// Lignes choisies depuis le dernier appel, à transmettre aux plugins.
    pub fn take_activated(&mut self) -> Vec<(PanelId, String, String)> {
        std::mem::take(&mut self.activated)
    }

    /// Oublie les panneaux fermés ; renvoie ceux oubliés.
    pub fn retain(&mut self, exists: impl Fn(PanelId) -> bool) -> Vec<PanelId> {
        let closed: Vec<PanelId> = self.known.iter().copied().filter(|p| !exists(*p)).collect();
        for panel in &closed {
            self.known.remove(panel);
            self.contents.remove(panel);
            self.titles.remove(panel);
        }
        closed
    }

    /// Contenu du panneau `panel`.
    pub fn lines(&self, panel: PanelId) -> &[PanelLine] {
        self.contents.get(&panel).map_or(&[], |(_, lines)| lines)
    }
}

/// Ligne mise en forme.
struct Shaped {
    buffer: Buffer,
    indent: u32,
    selectable: bool,
}

/// Vue d'un panneau de plugin.
pub struct PluginPanelView {
    panel: PanelId,
    kind: String,
    store: SharedPluginPanels,
    settings: ViewSettings,
    scale: f32,
    bounds: Rect,
    /// Génération du contenu mis en forme, et sa police.
    shaped_generation: Option<(u64, ViewSettings, u32)>,
    rows: Vec<Shaped>,
    selected: usize,
    /// Première ligne affichée.
    first: usize,
    pending_scroll: f32,
}

impl std::fmt::Debug for PluginPanelView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginPanelView")
            .field("panel", &self.panel)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl PluginPanelView {
    /// Vue du panneau `panel`, de type `kind`.
    pub fn new(
        panel: PanelId,
        kind: &str,
        store: SharedPluginPanels,
        settings: ViewSettings,
        scale: f32,
    ) -> Self {
        Self {
            panel,
            kind: kind.to_owned(),
            store,
            settings,
            scale,
            bounds: Rect::default(),
            shaped_generation: None,
            rows: Vec::new(),
            selected: 0,
            first: 0,
            pending_scroll: 0.0,
        }
    }

    fn style(&self) -> Style {
        let font_size = self.settings.font_size * self.scale;
        Style {
            family: self.settings.font_family.clone(),
            font_size,
            line_height: (font_size * self.settings.line_height).round(),
            scale: self.scale,
        }
    }

    fn row_height(&self) -> f32 {
        self.style().line_height.max(1.0)
    }

    fn padding(&self) -> f32 {
        self.style().px(6.0)
    }

    fn visible_rows(&self) -> usize {
        ((self.bounds.height - 2.0 * self.padding()) / self.row_height())
            .floor()
            .max(1.0) as usize
    }

    /// Garde la ligne choisie visible.
    fn follow(&mut self) {
        let visible = self.visible_rows();
        if self.selected < self.first {
            self.first = self.selected;
        } else if self.selected >= self.first + visible {
            self.first = self.selected + 1 - visible;
        }
    }

    /// Choisit la prochaine ligne sélectionnable dans la direction `step`.
    fn move_selection(&mut self, step: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as isize - 1;
        let mut index = (self.selected as isize + step).clamp(0, last);
        let direction = step.signum();
        while !self.rows[index as usize].selectable && direction != 0 {
            let next = index + direction;
            if !(0..=last).contains(&next) {
                break;
            }
            index = next;
        }
        if self.rows[index as usize].selectable {
            self.selected = index as usize;
        }
        self.follow();
    }

    /// Transmet la ligne choisie au plugin.
    fn activate(&mut self) -> ViewAction {
        let value = self
            .store
            .borrow()
            .lines(self.panel)
            .get(self.selected)
            .and_then(|l| l.value.clone());
        match value {
            Some(value) => {
                self.store
                    .borrow_mut()
                    .activated
                    .push((self.panel, self.kind.clone(), value));
                ViewAction::Handled
            }
            None => ViewAction::Ignored,
        }
    }

    /// Choisit la ligne de valeur `wanted`, demandée par le plugin.
    fn apply_selection(&mut self, wanted: Option<String>) {
        let Some(wanted) = wanted else {
            return;
        };
        let index = self
            .store
            .borrow()
            .lines(self.panel)
            .iter()
            .position(|l| l.value.as_deref() == Some(wanted.as_str()));
        match index {
            Some(index) => {
                self.selected = index;
                self.follow();
            }
            // Pas encore dans le contenu : réessayé au prochain contenu.
            None => {
                self.store
                    .borrow_mut()
                    .selections
                    .insert(self.panel, wanted);
            }
        }
    }

    /// Nom de la touche, comme les manifestes la déclarent (`left`, `f2`, `ctrl+d`…).
    fn key_name(combo: &KeyCombo) -> String {
        combo.to_string().to_lowercase()
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let offset = y - self.bounds.y - self.padding();
        if offset < 0.0 {
            return None;
        }
        let row = self.first + (offset / self.row_height()) as usize;
        (row < self.rows.len()).then_some(row)
    }
}

/// Empreinte de l'apparence (thème) pour la mise en forme.
fn theme_key(theme: &Theme) -> u32 {
    let c = theme.foreground;
    u32::from_be_bytes([c.r, c.g, c.b, theme.accent.r])
}

impl PanelView for PluginPanelView {
    fn set_bounds(&mut self, bounds: Rect) {
        self.bounds = bounds;
    }

    fn bounds(&self) -> Rect {
        self.bounds
    }

    fn set_settings(&mut self, settings: &ViewSettings) {
        self.settings = settings.clone();
    }

    fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
    }

    fn prepare(&mut self, text: &mut TextSystem, cx: &PanelContext<'_>) {
        let wanted = self.store.borrow_mut().selections.remove(&self.panel);
        let generation = {
            let mut store = self.store.borrow_mut();
            if store.known.insert(self.panel) {
                store.opened.push((self.panel, self.kind.clone()));
            }
            store.contents.get(&self.panel).map_or(0, |(g, _)| *g)
        };
        let key = (generation, self.settings.clone(), theme_key(cx.theme));
        if self.shaped_generation.as_ref() == Some(&key) {
            self.apply_selection(wanted);
            return;
        }
        let style = self.style();
        let metrics = style.metrics();
        let store = self.store.borrow();
        let lines = store.lines(self.panel);
        let mut rows = Vec::with_capacity(lines.len());
        for line in lines {
            let mut buffer = Buffer::new(text.font_system(), metrics);
            buffer.set_wrap(Wrap::None);
            buffer.set_size(None, Some(metrics.line_height));
            let base = attrs(&style.family);
            let spans = line.spans.iter().map(|span| {
                let color = span
                    .color
                    .map_or(cx.theme.foreground, |c| c.resolve(cx.theme));
                let mut attrs = base
                    .clone()
                    .color(cosmic_text::Color::rgba(color.r, color.g, color.b, color.a));
                if span.bold {
                    attrs = attrs.weight(cosmic_text::Weight::BOLD);
                }
                if span.italic {
                    attrs = attrs.style(cosmic_text::Style::Italic);
                }
                (span.text.as_str(), attrs)
            });
            buffer.set_rich_text(spans, &base, Shaping::Advanced, None);
            buffer.shape_until_scroll(text.font_system(), false);
            rows.push(Shaped {
                buffer,
                indent: line.indent,
                selectable: line.value.is_some(),
            });
        }
        drop(store);
        self.rows = rows;
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        if self.rows.get(self.selected).is_some_and(|r| !r.selectable) {
            self.move_selection(1);
        }
        self.shaped_generation = Some(key);
        self.apply_selection(wanted);
    }

    fn draw<'a>(&'a self, layer: &mut Layer<'a>, cx: &PanelContext<'_>) {
        layer.quads.push(Quad::new(self.bounds, cx.theme.panel));
        let padding = self.padding();
        let height = self.row_height();
        let indent = self.style().px(16.0);
        let visible = self.visible_rows() + 1;
        for (offset, row) in self.rows.iter().skip(self.first).take(visible).enumerate() {
            let index = self.first + offset;
            let y = self.bounds.y + padding + offset as f32 * height;
            if index == self.selected && row.selectable {
                let color = if cx.focused {
                    cx.theme.list_selection
                } else {
                    cx.theme.current_line
                };
                layer.quads.push(Quad::new(
                    Rect::new(self.bounds.x, y, self.bounds.width, height),
                    color,
                ));
            }
            layer.texts.push(TextItem {
                buffer: &row.buffer,
                left: self.bounds.x + padding + row.indent as f32 * indent,
                top: y,
                clip: self.bounds,
                color: cx.theme.foreground,
            });
        }
    }

    fn scroll_by(&mut self, _dx: f32, dy: f32, _smooth: bool, _now: Instant) {
        self.pending_scroll += dy;
        let lines = (self.pending_scroll / self.row_height()).trunc();
        if lines != 0.0 {
            self.pending_scroll -= lines * self.row_height();
            let max = self.rows.len().saturating_sub(self.visible_rows());
            self.first = (self.first as isize + lines as isize).clamp(0, max as isize) as usize;
        }
    }

    fn pointer_at(&self, _x: f32, _y: f32) -> Pointer {
        Pointer::Default
    }

    fn takes_keyboard(&self) -> bool {
        true
    }

    fn key(&mut self, combo: &KeyCombo) -> ViewAction {
        // Touches déclarées par le panneau : au plugin, avec la ligne choisie.
        let name = Self::key_name(combo);
        let declared = self
            .store
            .borrow()
            .kind_keys
            .get(&self.kind)
            .is_some_and(|keys| keys.iter().any(|k| k.eq_ignore_ascii_case(&name)));
        if declared {
            let value = self
                .store
                .borrow()
                .lines(self.panel)
                .get(self.selected)
                .and_then(|l| l.value.clone());
            self.store
                .borrow_mut()
                .keys
                .push((self.panel, self.kind.clone(), name, value));
            return ViewAction::Handled;
        }
        if combo.modifiers != cupride_core::keymap::Modifiers::NONE {
            return ViewAction::Ignored;
        }
        let page = self.visible_rows().max(1) as isize;
        match combo.key {
            Key::Named(NamedKey::Up) => self.move_selection(-1),
            Key::Named(NamedKey::Down) => self.move_selection(1),
            Key::Named(NamedKey::PageUp) => self.move_selection(-page),
            Key::Named(NamedKey::PageDown) => self.move_selection(page),
            Key::Named(NamedKey::Home) => self.move_selection(isize::MIN / 2),
            Key::Named(NamedKey::End) => self.move_selection(isize::MAX / 2),
            Key::Named(NamedKey::Enter | NamedKey::Space) => return self.activate(),
            _ => return ViewAction::Ignored,
        }
        ViewAction::Handled
    }

    fn click(&mut self, _x: f32, y: f32, clicks: u8) -> ViewAction {
        let Some(row) = self.row_at(y) else {
            return ViewAction::Handled;
        };
        if self.rows[row].selectable {
            self.selected = row;
            if clicks >= 2 {
                return self.activate();
            }
        }
        ViewAction::Handled
    }

    fn title(&self) -> Option<String> {
        let store = self.store.borrow();
        store
            .titles
            .get(&self.panel)
            .or_else(|| store.kind_titles.get(&self.kind))
            .cloned()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cupride_core::Editor;
    use cupride_core::keymap::Platform;

    fn line(text: &str, value: Option<&str>) -> PanelLine {
        PanelLine {
            spans: vec![PanelSpan {
                text: text.to_owned(),
                color: Some(PanelColor::Accent),
                bold: false,
                italic: false,
            }],
            value: value.map(ToOwned::to_owned),
            indent: 0,
        }
    }

    #[test]
    fn ouverture_selection_et_choix() {
        let store = PluginPanels::shared();
        store.borrow_mut().set_kind_title("md.apercu", "Aperçu");
        let panel = PanelId::new(3);
        let mut view = PluginPanelView::new(
            panel,
            "md.apercu",
            Rc::clone(&store),
            ViewSettings::default(),
            1.0,
        );
        view.set_bounds(Rect::new(0.0, 0.0, 300.0, 200.0));
        let editor = Editor::new();
        let theme = Theme::default();
        let cx = PanelContext {
            editor: &editor,
            panel,
            theme: &theme,
            focused: true,
            cursors_visible: true,
        };
        let mut text = TextSystem::new();
        view.prepare(&mut text, &cx);
        // Première préparation : le plugin est prévenu une fois.
        assert_eq!(
            store.borrow_mut().take_opened(),
            [(panel, "md.apercu".to_owned())]
        );
        view.prepare(&mut text, &cx);
        assert!(store.borrow_mut().take_opened().is_empty());
        assert_eq!(view.title().as_deref(), Some("Aperçu"));
        store.borrow_mut().set_content(
            panel,
            vec![
                line("Titres", None),
                line("Introduction", Some("1")),
                line("Suite", Some("2")),
            ],
        );
        view.prepare(&mut text, &cx);
        // La ligne non sélectionnable est sautée.
        assert_eq!(view.selected, 1);
        let combo = |t: &str| KeyCombo::parse(t, Platform::Other).unwrap();
        assert_eq!(view.key(&combo("down")), ViewAction::Handled);
        assert_eq!(view.key(&combo("enter")), ViewAction::Handled);
        assert_eq!(view.key(&combo("up")), ViewAction::Handled);
        assert_eq!(view.selected, 1, "pas sur la ligne de titre");
        assert_eq!(
            store.borrow_mut().take_activated(),
            [(panel, "md.apercu".to_owned(), "2".to_owned())]
        );
        store.borrow_mut().set_title(panel, "README".to_owned());
        assert_eq!(view.title().as_deref(), Some("README"));
        assert_eq!(store.borrow_mut().retain(|_| false), [panel]);
        assert!(store.borrow().lines(panel).is_empty());
    }
}
