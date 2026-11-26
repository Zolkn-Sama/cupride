//! Panneau d'une liste d'emplacements : diagnostics du projet, références… En tête le bilan,
//! puis chaque fichier et ses emplacements. Flèches, pages, Début et Fin pour se déplacer ;
//! Entrée (ou un double clic) ouvre le fichier à l'emplacement, Espace (ou un clic) en aperçu.

use std::any::Any;
use std::collections::HashMap;
use std::time::Instant;

use cupride_core::Editor;
use cupride_core::command::quote;
use cupride_core::diagnostics::{LocationList, Severity};
use cupride_core::keymap::{Key, KeyCombo, Modifiers, NamedKey};
use cupride_core::layout::PanelId;
use cupride_render::{Color, Layer, Quad, Rect, TextSystem};

use crate::editor_view::ViewSettings;
use crate::label::Label;
use crate::panels::{PanelContext, PanelView, ViewAction};
use crate::style::Style;
use crate::theme::Theme;

/// Une ligne du panneau : un fichier, ou un de ses emplacements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Row {
    File(usize),
    Item(usize, usize),
}

/// Couleur d'une gravité.
pub fn severity_color(theme: &Theme, severity: Severity) -> Color {
    match severity {
        Severity::Error => theme.error,
        Severity::Warning => theme.warning,
        Severity::Information => theme.info,
        Severity::Hint => theme.muted,
    }
}

/// Vue d'un panneau d'emplacements, de type `kind`.
pub struct LocationsView {
    kind: String,
    panel: PanelId,
    settings: ViewSettings,
    scale: f32,
    bounds: Rect,
    list: LocationList,
    rows: Vec<Row>,
    selected: Option<Row>,
    scroll: f32,
    follow: bool,
    summary: Label,
    labels: HashMap<Row, Label>,
}

impl std::fmt::Debug for LocationsView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocationsView")
            .field("kind", &self.kind)
            .field("panel", &self.panel)
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl LocationsView {
    /// Vue du panneau `panel`, qui montre la liste `kind` de l'éditeur.
    pub fn new(kind: &str, panel: PanelId, settings: ViewSettings, scale: f32) -> Self {
        Self {
            kind: kind.to_owned(),
            panel,
            settings,
            scale,
            bounds: Rect::default(),
            list: LocationList::default(),
            rows: Vec::new(),
            selected: None,
            scroll: 0.0,
            follow: false,
            summary: Label::default(),
            labels: HashMap::new(),
        }
    }

    fn style(&self) -> Style {
        self.settings.style(self.scale)
    }

    fn row_height(&self) -> f32 {
        let style = self.style();
        style.line_height + style.px(4.0)
    }

    fn padding(&self) -> f32 {
        self.style().px(6.0)
    }

    fn list_top(&self) -> f32 {
        self.bounds.y + self.padding() + self.row_height()
    }

    fn visible_height(&self) -> f32 {
        (self.bounds.bottom() - self.list_top()).max(0.0)
    }

    fn max_scroll(&self) -> f32 {
        (self.rows.len() as f32 * self.row_height() + self.padding() - self.visible_height())
            .max(0.0)
    }

    fn selected_index(&self) -> Option<usize> {
        self.rows.iter().position(|r| Some(*r) == self.selected)
    }

    /// Liste à jour avec l'éditeur.
    pub fn sync(&mut self, editor: &Editor) {
        let list = editor.location_list(&self.kind).unwrap_or_default();
        if list == self.list {
            return;
        }
        if list.generation != self.list.generation {
            self.labels.clear();
        }
        self.list = list;
        self.rows.clear();
        for (file, entry) in self.list.files.iter().enumerate() {
            self.rows.push(Row::File(file));
            self.rows
                .extend((0..entry.items.len()).map(|item| Row::Item(file, item)));
        }
        if self.selected.is_none_or(|s| !self.rows.contains(&s)) {
            self.selected = self
                .rows
                .iter()
                .copied()
                .find(|r| matches!(r, Row::Item(..)));
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let index = self.selected_index().unwrap_or(0) as isize + delta;
        let index = index.clamp(0, self.rows.len() as isize - 1) as usize;
        self.selected = Some(self.rows[index]);
        self.follow = true;
    }

    /// Commande qui ouvre l'emplacement sélectionné (sur un fichier : son premier).
    fn open(&self, preview: bool) -> ViewAction {
        let (file, item) = match self.selected {
            Some(Row::File(file)) => (file, 0),
            Some(Row::Item(file, item)) => (file, item),
            None => return ViewAction::Handled,
        };
        let Some(entry) = self.list.files.get(file) else {
            return ViewAction::Handled;
        };
        let Some(location) = entry.items.get(item) else {
            return ViewAction::Handled;
        };
        let preview = if preview { " --preview" } else { "" };
        ViewAction::Run(format!(
            "file open{preview} {} --line {} --column {}",
            quote(&entry.path.to_string_lossy()),
            location.line,
            location.column
        ))
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let offset = y - self.list_top() + self.scroll;
        if offset < 0.0 {
            return None;
        }
        let index = (offset / self.row_height().max(1.0)) as usize;
        (index < self.rows.len()).then_some(index)
    }

    fn reveal_selection(&mut self) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let height = self.row_height();
        let top = index as f32 * height;
        if top < self.scroll {
            self.scroll = top;
        } else if top + height > self.scroll + self.visible_height() {
            self.scroll = top + height - self.visible_height();
        }
    }

    /// Chemin affiché : relatif au projet s'il y en a un.
    fn display_path(editor: &Editor, path: &std::path::Path) -> String {
        editor
            .project()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

impl PanelView for LocationsView {
    fn set_bounds(&mut self, bounds: Rect) {
        self.bounds = bounds;
    }

    fn bounds(&self) -> Rect {
        self.bounds
    }

    fn set_settings(&mut self, settings: &ViewSettings) {
        if settings != &self.settings {
            self.settings = settings.clone();
            self.labels.clear();
        }
    }

    fn set_scale(&mut self, scale: f32) {
        if (scale - self.scale).abs() > f32::EPSILON && scale > 0.0 {
            self.scroll *= scale / self.scale;
            self.scale = scale;
            self.labels.clear();
        }
    }

    fn prepare(&mut self, text: &mut TextSystem, cx: &PanelContext<'_>) {
        self.sync(cx.editor);
        if std::mem::take(&mut self.follow) {
            self.reveal_selection();
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
        let style = self.style();
        let metrics = style.metrics();
        self.summary
            .set(text, &self.list.title, &style.family, metrics);
        let height = self.row_height().max(1.0);
        let first = (self.scroll / height) as usize;
        let count = (self.bounds.height / height).ceil() as usize + 1;
        let visible: Vec<Row> = self.rows.iter().skip(first).take(count).copied().collect();
        self.labels.retain(|row, _| visible.contains(row));
        for row in visible {
            let content = match row {
                Row::File(file) => {
                    let entry = &self.list.files[file];
                    format!(
                        "{} ({})",
                        Self::display_path(cx.editor, &entry.path),
                        entry.items.len()
                    )
                }
                Row::Item(file, item) => {
                    let location = &self.list.files[file].items[item];
                    let symbol = location.severity.map_or("", Severity::symbol);
                    format!(
                        "{:>5}:{:<3} {symbol} {}",
                        location.line, location.column, location.text
                    )
                }
            };
            self.labels
                .entry(row)
                .or_default()
                .set(text, &content, &style.family, metrics);
        }
    }

    fn draw<'a>(&'a self, layer: &mut Layer<'a>, cx: &PanelContext<'_>) {
        let theme = cx.theme;
        layer.quads.push(Quad::new(self.bounds, theme.panel));
        let style = self.style();
        let padding = self.padding();
        let height = self.row_height();
        let text_offset = ((height - style.line_height) / 2.0).round();
        layer.texts.extend(self.summary.item(
            self.bounds.x + padding,
            self.bounds.y + padding + text_offset,
            self.bounds,
            theme.muted,
        ));
        let list = Rect::new(
            self.bounds.x,
            self.list_top(),
            self.bounds.width,
            self.visible_height(),
        );
        let selected = self.selected_index();
        for (index, row) in self.rows.iter().enumerate() {
            let top = list.y + index as f32 * height - self.scroll;
            if top + height < list.y {
                continue;
            }
            if top > list.bottom() {
                break;
            }
            if Some(index) == selected {
                let color = if cx.focused {
                    theme.list_selection
                } else {
                    theme.current_line
                };
                let rect = Rect::new(list.x, top, list.width, height);
                layer.quads.push(Quad::new(rect.intersect(&list), color));
            }
            let Some(label) = self.labels.get(row) else {
                continue;
            };
            let (indent, color) = match *row {
                Row::File(_) => (0.0, theme.foreground),
                Row::Item(file, item) => (
                    style.px(8.0),
                    self.list.files[file].items[item]
                        .severity
                        .map_or(theme.muted, |s| severity_color(theme, s)),
                ),
            };
            layer.texts.extend(label.item(
                list.x + padding + indent,
                top + text_offset,
                list,
                color,
            ));
        }
    }

    fn scroll_by(&mut self, _dx: f32, dy: f32, _smooth: bool, _now: Instant) {
        self.scroll = (self.scroll + dy).clamp(0.0, self.max_scroll());
    }

    fn takes_keyboard(&self) -> bool {
        true
    }

    fn key(&mut self, combo: &KeyCombo) -> ViewAction {
        if combo.modifiers != Modifiers::NONE {
            return ViewAction::Ignored;
        }
        let page = (self.visible_height() / self.row_height().max(1.0)).max(1.0) as isize;
        match combo.key {
            Key::Named(NamedKey::Up) => self.move_selection(-1),
            Key::Named(NamedKey::Down) => self.move_selection(1),
            Key::Named(NamedKey::PageUp) => self.move_selection(-page),
            Key::Named(NamedKey::PageDown) => self.move_selection(page),
            Key::Named(NamedKey::Home) => self.move_selection(isize::MIN / 2),
            Key::Named(NamedKey::End) => self.move_selection(isize::MAX / 2),
            Key::Named(NamedKey::Enter) => return self.open(false),
            Key::Named(NamedKey::Space) => return self.open(true),
            _ => return ViewAction::Ignored,
        }
        ViewAction::Handled
    }

    fn click(&mut self, _x: f32, y: f32, clicks: u8) -> ViewAction {
        let Some(index) = self.row_at(y) else {
            return ViewAction::Handled;
        };
        self.selected = Some(self.rows[index]);
        self.open(clicks < 2)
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
    use std::path::PathBuf;

    use cupride_core::diagnostics::{Location, LocationFile};

    use super::*;

    #[test]
    fn emplacements_et_ouverture() {
        let mut view =
            LocationsView::new("diagnostics", PanelId::new(1), ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 300.0, 400.0));
        view.list = LocationList {
            title: "2".to_owned(),
            generation: 1,
            files: vec![LocationFile {
                path: PathBuf::from("/p/a b.c"),
                items: vec![
                    Location {
                        line: 3,
                        column: 5,
                        text: "x".to_owned(),
                        severity: Some(Severity::Error),
                    },
                    Location {
                        line: 9,
                        column: 1,
                        text: "y".to_owned(),
                        severity: None,
                    },
                ],
            }],
        };
        view.rows = vec![Row::File(0), Row::Item(0, 0), Row::Item(0, 1)];
        view.selected = Some(Row::Item(0, 0));
        assert_eq!(
            view.open(false),
            ViewAction::Run("file open '/p/a b.c' --line 3 --column 5".to_owned())
        );
        let combo = |t| KeyCombo::parse(t, cupride_core::keymap::Platform::Other).unwrap();
        assert_eq!(view.key(&combo("down")), ViewAction::Handled);
        assert!(
            matches!(view.key(&combo("space")), ViewAction::Run(c) if c.contains("--preview") && c.contains("--line 9"))
        );
        assert_eq!(view.key(&combo("ctrl+p")), ViewAction::Ignored);
        // Sans liste dans l'éditeur : vide.
        view.sync(&Editor::new());
        assert!(view.rows.is_empty());
    }
}
