//! Vue d'un panneau terminal : la grille de l'émulateur, dessinée cellule par cellule.
//!
//! Les sessions (processus et émulation) sont tenues par [`Terminals`], partagé par les vues de
//! toutes les fenêtres : un terminal déplacé dans une autre fenêtre garde son processus. Seules
//! les lignes que l'émulateur signale comme modifiées sont relues et remises en forme ; le
//! reste de la grille est redessiné depuis le cache.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use cupride_core::keymap::{Key, KeyCombo, Modifiers, NamedKey};
use cupride_core::layout::PanelId;
use cupride_render::text::{Buffer, Metrics, Shaping, Wrap, cosmic_text};
use cupride_render::{Color, Layer, Quad, Rect, TextItem, TextSystem};
use cupride_terminal::{
    Cell, CursorShape, Damage, KeyModifiers, Link, MouseAction, MouseButton, MouseEvent, Palette,
    Rgb, SelectionKind, Session, Shell, Size, TermKey, Update, Waker,
};

use crate::editor_view::{Pointer, ViewSettings};
use crate::label::attrs;
use crate::panels::{PanelContext, PanelView, ViewAction};
use crate::theme::Theme;

/// Lancement des nouveaux terminaux : shell, dossier, historique.
#[derive(Debug, Clone)]
pub struct TerminalLaunch {
    /// Programme lancé.
    pub shell: Shell,
    /// Dossier de départ (le projet), sinon le dossier personnel.
    pub cwd: Option<PathBuf>,
    /// Lignes d'historique gardées.
    pub scrollback: usize,
}

impl Default for TerminalLaunch {
    fn default() -> Self {
        Self {
            shell: Shell::user_default(),
            cwd: None,
            scrollback: cupride_terminal::DEFAULT_SCROLLBACK,
        }
    }
}

/// Sessions des terminaux, par panneau.
#[derive(Debug)]
pub struct Terminals {
    sessions: HashMap<PanelId, Session>,
    launch: TerminalLaunch,
    waker: Waker,
}

/// Sessions partagées par les vues de toutes les fenêtres et l'application.
pub type SharedTerminals = Rc<RefCell<Terminals>>;

impl Terminals {
    /// Aucune session ; `waker` réveille l'application quand un terminal écrit.
    pub fn new(waker: Waker) -> Self {
        Self {
            sessions: HashMap::new(),
            launch: TerminalLaunch::default(),
            waker,
        }
    }

    /// Partagé.
    pub fn shared(waker: Waker) -> SharedTerminals {
        Rc::new(RefCell::new(Self::new(waker)))
    }

    /// Réglages des prochains terminaux lancés (les terminaux ouverts gardent les leurs).
    pub fn set_launch(&mut self, launch: TerminalLaunch) {
        self.launch = launch;
    }

    /// Session du panneau `panel`, lancée à la taille `size` si elle n'existe pas encore.
    pub fn ensure(&mut self, panel: PanelId, size: Size) -> &mut Session {
        let launch = &self.launch;
        let waker = &self.waker;
        self.sessions.entry(panel).or_insert_with(|| {
            Session::spawn(
                launch.shell.clone(),
                launch.cwd.as_deref(),
                size,
                launch.scrollback,
                waker.clone(),
            )
        })
    }

    /// Lance `shell` dans `cwd` pour le panneau `panel`, à la place de son programme s'il en a
    /// déjà un (l'historique est gardé), sous le titre `label`.
    pub fn launch(
        &mut self,
        panel: PanelId,
        shell: Shell,
        cwd: Option<&std::path::Path>,
        label: Option<String>,
    ) -> &mut Session {
        let session = match self.sessions.entry(panel) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                let session = entry.into_mut();
                session.replace(shell, cwd);
                session
            }
            std::collections::hash_map::Entry::Vacant(entry) => entry.insert(Session::spawn(
                shell,
                cwd,
                Size::default(),
                self.launch.scrollback,
                self.waker.clone(),
            )),
        };
        session.set_label(label);
        session
    }

    /// Session du panneau `panel`, si elle existe.
    pub fn get(&self, panel: PanelId) -> Option<&Session> {
        self.sessions.get(&panel)
    }

    /// Session du panneau `panel`, modifiable.
    pub fn get_mut(&mut self, panel: PanelId) -> Option<&mut Session> {
        self.sessions.get_mut(&panel)
    }

    /// Relève la sortie de toutes les sessions ; renvoie celles qui ont changé.
    pub fn poll(&mut self) -> Vec<(PanelId, Update)> {
        self.sessions
            .iter_mut()
            .map(|(panel, session)| (*panel, session.poll()))
            .filter(|(_, update)| *update != Update::default())
            .collect()
    }

    /// Ferme les sessions des panneaux qui n'existent plus (leur processus est arrêté).
    pub fn retain(&mut self, exists: impl Fn(PanelId) -> bool) {
        self.sessions.retain(|panel, _| exists(*panel));
    }

    /// Nombre de sessions.
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Aucune session.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }
}

/// Couleurs ANSI sur fond sombre.
const DARK_ANSI: [u32; 16] = [
    0x1e2127, 0xe06c75, 0x98c379, 0xd19a66, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf, 0x5c6370,
    0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
];

/// Couleurs ANSI sur fond clair.
const LIGHT_ANSI: [u32; 16] = [
    0x000000, 0xc91b00, 0x00a600, 0x9d7a00, 0x0225c7, 0xb400b4, 0x00a3a8, 0x6e6e6e, 0x686868,
    0xe0372b, 0x00b700, 0xb8a000, 0x2d5bd6, 0xd335d3, 0x00b8bd, 0x3a3a3a,
];

fn rgb(color: Color) -> Rgb {
    Rgb::new(color.r, color.g, color.b)
}

fn color(rgb: Rgb) -> Color {
    Color::rgb(rgb.r, rgb.g, rgb.b)
}

/// Palette du terminal tirée du thème : texte, fond et curseur du thème, couleurs ANSI adaptées
/// à un fond sombre ou clair.
pub fn terminal_palette(theme: &Theme) -> Palette {
    let bg = theme.background;
    let luminance = 0.2126 * f32::from(bg.r) + 0.7152 * f32::from(bg.g) + 0.0722 * f32::from(bg.b);
    let ansi = if luminance < 128.0 {
        DARK_ANSI
    } else {
        LIGHT_ANSI
    };
    Palette {
        foreground: rgb(theme.foreground),
        background: rgb(theme.background),
        cursor: Some(rgb(theme.cursor)),
        ansi: ansi.map(Rgb::hex),
    }
}

/// Morceau de texte d'une ligne, mis en forme, placé à sa colonne.
struct Run {
    column: usize,
    buffer: Buffer,
    color: Color,
}

/// Ligne de la grille mise en forme, et ses rectangles.
#[derive(Default)]
struct CachedRow {
    /// Empreinte des cellules mises en forme ; `None` : pas encore mise en forme.
    hash: Option<u64>,
    runs: Vec<Run>,
    /// Fonds (couleur autre que celle du terminal), sélection et occurrence trouvée :
    /// (première colonne, dernière colonne exclue, couleur).
    backgrounds: Vec<(usize, usize, Color)>,
    /// Soulignements et barrés : (première colonne, dernière exclue, couleur, barré).
    lines: Vec<(usize, usize, Color, bool)>,
}

/// Vue d'un terminal.
pub struct TerminalView {
    panel: PanelId,
    terminals: SharedTerminals,
    settings: ViewSettings,
    scale: f32,
    bounds: Rect,
    /// Largeur d'une cellule et hauteur d'une ligne, en pixels physiques (0 : à mesurer).
    cell: (f32, f32),
    rows: Vec<CachedRow>,
    /// Lignes remises en forme au dernier `prepare` (mesure des zones redessinées).
    reshaped: usize,
    cursor: Option<(usize, usize, CursorShape, Color)>,
    /// Défilement en attente, en pixels, pas encore une ligne entière.
    pending_scroll: f32,
    modifiers: Modifiers,
    /// Le programme reçoit le glisser de la souris en cours (sinon : sélection).
    reporting_drag: bool,
    /// Cellule du clic qui a commencé la sélection en cours.
    press: Option<(usize, usize)>,
    title: Option<String>,
    exited: bool,
}

impl std::fmt::Debug for TerminalView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalView")
            .field("panel", &self.panel)
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}

impl TerminalView {
    /// Vue du terminal du panneau `panel`.
    pub fn new(
        panel: PanelId,
        terminals: SharedTerminals,
        settings: ViewSettings,
        scale: f32,
    ) -> Self {
        Self {
            panel,
            terminals,
            settings,
            scale,
            bounds: Rect::default(),
            cell: (0.0, 0.0),
            rows: Vec::new(),
            reshaped: 0,
            cursor: None,
            pending_scroll: 0.0,
            modifiers: Modifiers::NONE,
            reporting_drag: false,
            press: None,
            title: None,
            exited: false,
        }
    }

    /// Marge autour de la grille.
    fn padding(&self) -> f32 {
        (4.0 * self.scale).round()
    }

    fn metrics(&self) -> Metrics {
        let size = self.settings.font_size * self.scale;
        Metrics::new(size, (size * self.settings.line_height).round().max(1.0))
    }

    /// Mesure la cellule (police à chasse fixe).
    fn measure(&mut self, text: &mut TextSystem) {
        if self.cell.0 > 0.0 {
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
        let width = probe
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.x + g.w))
            .fold(0.0_f32, f32::max);
        self.cell = ((width / 10.0).max(1.0), metrics.line_height);
        self.rows.clear();
    }

    /// Taille de la grille qui tient dans la vue.
    fn grid_size(&self) -> Size {
        let (width, height) = self.cell;
        if width <= 0.0 {
            return Size::default();
        }
        let padding = self.padding();
        let cols = ((self.bounds.width - 2.0 * padding) / width)
            .floor()
            .max(2.0);
        let rows = ((self.bounds.height - 2.0 * padding) / height)
            .floor()
            .max(1.0);
        Size {
            rows: rows.min(f32::from(u16::MAX)) as u16,
            cols: cols.min(f32::from(u16::MAX)) as u16,
            cell_width: width.round() as u16,
            cell_height: height.round() as u16,
        }
    }

    /// Cellule (ligne, colonne) sous le point (`x`, `y`).
    fn cell_at(&self, x: f32, y: f32) -> (usize, usize) {
        let padding = self.padding();
        let (width, height) = (self.cell.0.max(1.0), self.cell.1.max(1.0));
        let column = ((x - self.bounds.x - padding) / width).floor().max(0.0) as usize;
        let line = ((y - self.bounds.y - padding) / height).floor().max(0.0) as usize;
        let size = self.grid_size();
        (
            line.min(usize::from(size.rows).saturating_sub(1)),
            column.min(usize::from(size.cols).saturating_sub(1)),
        )
    }

    /// Lignes remises en forme au dernier `prepare`.
    pub fn reshaped_rows(&self) -> usize {
        self.reshaped
    }

    fn with_session<R>(&self, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
        let mut terminals = self.terminals.borrow_mut();
        terminals.get_mut(self.panel).map(f)
    }

    fn mouse_event(&self, action: MouseAction, x: f32, y: f32) -> MouseEvent {
        let (line, column) = self.cell_at(x, y);
        MouseEvent {
            action,
            line,
            column,
            modifiers: cupride_terminal::Modifiers {
                shift: self.modifiers.shift,
                alt: self.modifiers.alt,
                ctrl: self.modifiers.ctrl,
            },
        }
    }

    /// Met en forme une ligne de cellules.
    fn shape_row(&self, text: &mut TextSystem, cells: &[Cell], theme: &Theme) -> CachedRow {
        let metrics = self.metrics();
        let family = &self.settings.font_family;
        let mut row = CachedRow::default();
        // Fonds, sélection, occurrence, soulignements : cellules voisines regroupées.
        let push_range =
            |ranges: &mut Vec<(usize, usize, Color)>, column: usize, c: Color| match ranges
                .last_mut()
            {
                Some((_, end, last)) if *end == column && *last == c => *end = column + 1,
                _ => ranges.push((column, column + 1, c)),
            };
        let match_color = Color::rgba(theme.accent.r, theme.accent.g, theme.accent.b, 110);
        for (column, cell) in cells.iter().enumerate() {
            let width = if cell.wide { 2 } else { 1 };
            if cell.spacer && !cell.selected && !cell.matched {
                continue;
            }
            if !cell.default_bg {
                for i in 0..width {
                    push_range(&mut row.backgrounds, column + i, color(cell.bg));
                }
            }
            if cell.selected {
                push_range(&mut row.backgrounds, column, theme.selection);
            }
            if cell.matched {
                push_range(&mut row.backgrounds, column, match_color);
            }
            let line_color = color(cell.underline_color.unwrap_or(cell.fg));
            for (on, strike) in [
                (cell.underline != cupride_terminal::Underline::None, false),
                (cell.strikeout, true),
            ] {
                if !on {
                    continue;
                }
                match row.lines.last_mut() {
                    Some((_, end, c, s)) if *end == column && *c == line_color && *s == strike => {
                        *end = column + width;
                    }
                    _ => row.lines.push((column, column + width, line_color, strike)),
                }
            }
        }
        // Texte : morceaux de même style ; chaque caractère non ASCII à part, placé à sa
        // colonne, pour que la grille reste alignée quelle que soit la police de secours.
        let mut start = 0;
        while start < cells.len() {
            let cell = &cells[start];
            if cell.spacer || (cell.c == ' ' && cell.combining.is_empty()) {
                start += 1;
                continue;
            }
            let single = !cell.c.is_ascii() || cell.wide || !cell.combining.is_empty();
            let mut end = start + 1;
            if !single {
                while end < cells.len() {
                    let next = &cells[end];
                    if next.spacer
                        || !next.c.is_ascii()
                        || next.wide
                        || !next.combining.is_empty()
                        || next.fg != cell.fg
                        || next.bold != cell.bold
                        || next.italic != cell.italic
                    {
                        break;
                    }
                    end += 1;
                }
            }
            let mut content = String::new();
            for c in &cells[start..end] {
                content.push(c.c);
                content.extend(&c.combining);
            }
            let trimmed = content.trim_end();
            if !trimmed.is_empty() {
                let mut style = attrs(family);
                if cell.bold {
                    style = style.weight(cosmic_text::Weight::BOLD);
                }
                if cell.italic {
                    style = style.style(cosmic_text::Style::Italic);
                }
                let mut buffer = Buffer::new(text.font_system(), metrics);
                buffer.set_wrap(Wrap::None);
                buffer.set_size(None, Some(metrics.line_height));
                buffer.set_text(trimmed, &style, Shaping::Advanced, None);
                buffer.shape_until_scroll(text.font_system(), false);
                row.runs.push(Run {
                    column: start,
                    buffer,
                    color: color(cell.fg),
                });
            }
            start = end;
        }
        row
    }

    /// Partie des touches que garde l'IDE : raccourcis de l'interface plutôt que du terminal.
    fn ide_shortcut(combo: &KeyCombo) -> Option<ViewAction> {
        let m = combo.modifiers;
        let mac = cfg!(target_os = "macos");
        // Cmd sous macOS, Ctrl+Maj ailleurs : copier, coller, chercher, effacer ; les autres
        // vont aux raccourcis de l'IDE.
        let ide = if mac { m.meta } else { m.ctrl && m.shift };
        if ide {
            return Some(match combo.key {
                Key::Char('c') => ViewAction::Run("terminal copy".to_owned()),
                Key::Char('v') => ViewAction::Run("terminal paste".to_owned()),
                Key::Char('f') => ViewAction::CommandLine("terminal find ".to_owned()),
                Key::Char('k') if mac => ViewAction::Run("terminal clear".to_owned()),
                _ => ViewAction::Ignored,
            });
        }
        // Super (Windows, Linux) et changement d'onglet : à l'IDE.
        if m.meta {
            return Some(ViewAction::Ignored);
        }
        if m.ctrl
            && matches!(
                combo.key,
                Key::Named(NamedKey::Tab | NamedKey::PageUp | NamedKey::PageDown) | Key::Char('`')
            )
        {
            return Some(ViewAction::Ignored);
        }
        None
    }
}

/// Touche du keymap pour le terminal.
fn term_key(key: Key) -> Option<TermKey> {
    Some(match key {
        Key::Char(c) => TermKey::Char(c),
        Key::F(n) => TermKey::F(n),
        Key::Named(named) => match named {
            NamedKey::Enter => TermKey::Enter,
            NamedKey::Tab => TermKey::Tab,
            NamedKey::Backspace => TermKey::Backspace,
            NamedKey::Delete => TermKey::Delete,
            NamedKey::Escape => TermKey::Escape,
            NamedKey::Space => TermKey::Space,
            NamedKey::Left => TermKey::Left,
            NamedKey::Right => TermKey::Right,
            NamedKey::Up => TermKey::Up,
            NamedKey::Down => TermKey::Down,
            NamedKey::Home => TermKey::Home,
            NamedKey::End => TermKey::End,
            NamedKey::PageUp => TermKey::PageUp,
            NamedKey::PageDown => TermKey::PageDown,
            NamedKey::Insert => TermKey::Insert,
        },
    })
}

/// Commande qui suit le lien de la cellule (`line`, `column`) : fichier ouvert à sa ligne, ou
/// adresse ouverte dans le navigateur. `None` sans lien, ou pour un fichier qui n'existe pas.
fn link_action(session: &Session, line: usize, column: usize) -> Option<ViewAction> {
    use cupride_core::command::quote;
    match session.emulator().link_at(line, column)? {
        Link::Url(url) => Some(ViewAction::Run(format!("ui open-url {}", quote(&url)))),
        Link::Path { path, line, column } => {
            let path = resolve_path(&path, session.cwd())?;
            let mut command = format!("file open {} --line {line}", quote(&path.to_string_lossy()));
            if let Some(column) = column {
                command.push_str(&format!(" --column {column}"));
            }
            Some(ViewAction::Run(command))
        }
    }
}

/// Chemin d'un lien : `~` pour le dossier personnel, relatif au dossier du terminal. `None`
/// s'il n'existe pas.
fn resolve_path(text: &str, cwd: Option<&std::path::Path>) -> Option<PathBuf> {
    let home =
        || std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let path = match text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        Some(rest) => home()?.join(rest),
        None => PathBuf::from(text),
    };
    let path = if path.is_absolute() {
        path
    } else {
        let base = cwd.map(ToOwned::to_owned).or_else(home)?;
        base.join(path)
    };
    path.is_file().then_some(path)
}

fn hash_cells(cells: &[Cell]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for cell in cells {
        cell.c.hash(&mut hasher);
        cell.combining.hash(&mut hasher);
        (cell.fg, cell.bg, cell.default_bg, cell.underline_color).hash(&mut hasher);
        (
            cell.bold,
            cell.italic,
            cell.strikeout,
            cell.wide,
            cell.spacer,
        )
            .hash(&mut hasher);
        (cell.selected, cell.matched).hash(&mut hasher);
        std::mem::discriminant(&cell.underline).hash(&mut hasher);
    }
    hasher.finish()
}

impl PanelView for TerminalView {
    fn set_bounds(&mut self, bounds: Rect) {
        self.bounds = bounds;
    }

    fn bounds(&self) -> Rect {
        self.bounds
    }

    fn set_settings(&mut self, settings: &ViewSettings) {
        if *settings != self.settings {
            self.settings = settings.clone();
            self.cell = (0.0, 0.0);
        }
    }

    fn set_scale(&mut self, scale: f32) {
        if scale != self.scale {
            self.scale = scale;
            self.cell = (0.0, 0.0);
        }
    }

    fn prepare(&mut self, text: &mut TextSystem, cx: &PanelContext<'_>) {
        self.measure(text);
        let size = self.grid_size();
        let terminals = Rc::clone(&self.terminals);
        let mut terminals = terminals.borrow_mut();
        let session = terminals.ensure(self.panel, size);
        session.resize(size);
        session.set_focus(cx.focused);
        self.title = Some(session.title());
        self.exited = !session.is_running();
        let emulator = session.emulator_mut();
        emulator.set_palette(terminal_palette(cx.theme));
        let rows = usize::from(emulator.size().rows);
        let damage = emulator.take_damage();
        // Vue neuve (panneau déplacé dans une autre fenêtre), police ou taille changées : tout
        // est à mettre en forme, quoi qu'en dise l'émulateur.
        let fresh = self.rows.len() != rows;
        if fresh {
            self.rows.clear();
            self.rows.resize_with(rows, CachedRow::default);
        }
        let dirty: Vec<usize> = match damage {
            _ if fresh => (0..rows).collect(),
            Damage::Full => (0..rows).collect(),
            Damage::Lines(lines) => {
                let mut dirty: Vec<usize> = lines.iter().map(|l| l.line).collect();
                dirty.sort_unstable();
                dirty.dedup();
                dirty
            }
        };
        let emulator = session.emulator();
        self.reshaped = 0;
        for line in dirty.into_iter().filter(|l| *l < rows) {
            let cells = emulator.row(line);
            let hash = hash_cells(&cells);
            if self.rows[line].hash == Some(hash) {
                continue;
            }
            let mut row = self.shape_row(text, &cells, cx.theme);
            row.hash = Some(hash);
            self.rows[line] = row;
            self.reshaped += 1;
        }
        let cursor = emulator.cursor();
        self.cursor = cursor.shape.map(|shape| {
            let shape = if cx.focused {
                shape
            } else {
                CursorShape::HollowBlock
            };
            (
                cursor.line,
                cursor.column,
                shape,
                cursor.color.map_or(cx.theme.cursor, color),
            )
        });
    }

    fn draw<'a>(&'a self, layer: &mut Layer<'a>, cx: &PanelContext<'_>) {
        layer
            .quads
            .push(Quad::new(self.bounds, cx.theme.background));
        let padding = self.padding();
        let (cell_width, line_height) = self.cell;
        let left = self.bounds.x + padding;
        let top = self.bounds.y + padding;
        let clip = self.bounds;
        let x_of = |column: usize| (left + column as f32 * cell_width).round();
        for (line, row) in self.rows.iter().enumerate() {
            let y = top + line as f32 * line_height;
            for &(start, end, c) in &row.backgrounds {
                let rect = Rect::new(x_of(start), y, x_of(end) - x_of(start), line_height);
                layer.quads.push(Quad::new(rect.intersect(&clip), c));
            }
            for run in &row.runs {
                layer.texts.push(TextItem {
                    buffer: &run.buffer,
                    left: x_of(run.column),
                    top: y,
                    clip,
                    color: run.color,
                });
            }
            let thickness = self.scale.round().max(1.0);
            for &(start, end, c, strike) in &row.lines {
                let ly = if strike {
                    y + (line_height / 2.0).round()
                } else {
                    y + line_height - 2.0 * thickness
                };
                let rect = Rect::new(x_of(start), ly, x_of(end) - x_of(start), thickness);
                layer.overlays.push(Quad::new(rect.intersect(&clip), c));
            }
        }
        if let Some((line, column, shape, c)) = self.cursor {
            let x = x_of(column);
            let y = top + line as f32 * line_height;
            let thin = (2.0 * self.scale).round().max(1.0);
            match shape {
                CursorShape::Block => {
                    let c = Color::rgba(c.r, c.g, c.b, 170);
                    layer.quads.push(Quad::new(
                        Rect::new(x, y, cell_width.round(), line_height),
                        c,
                    ));
                }
                CursorShape::Beam => layer
                    .overlays
                    .push(Quad::new(Rect::new(x, y, thin, line_height), c)),
                CursorShape::Underline => layer.overlays.push(Quad::new(
                    Rect::new(x, y + line_height - thin, cell_width.round(), thin),
                    c,
                )),
                CursorShape::HollowBlock => {
                    let w = cell_width.round();
                    let line = self.scale.round().max(1.0);
                    for rect in [
                        Rect::new(x, y, w, line),
                        Rect::new(x, y + line_height - line, w, line),
                        Rect::new(x, y, line, line_height),
                        Rect::new(x + w - line, y, line, line_height),
                    ] {
                        layer.overlays.push(Quad::new(rect, c));
                    }
                }
            }
        }
    }

    fn scroll_by(&mut self, _dx: f32, dy: f32, _smooth: bool, _now: Instant) {
        let line_height = self.cell.1.max(1.0);
        self.pending_scroll += dy;
        let lines = (self.pending_scroll / line_height).trunc();
        if lines == 0.0 {
            return;
        }
        self.pending_scroll -= lines * line_height;
        // Molette vers le haut : `dy` négatif, on remonte dans l'historique.
        let up = -(lines as i32);
        let (x, y) = (self.bounds.x + 1.0, self.bounds.y + 1.0);
        let event = self.mouse_event(MouseAction::Scroll(up), x, y);
        let shift = self.modifiers.shift;
        self.with_session(|session| {
            if shift || !session.mouse(event) {
                session.emulator_mut().scroll(up);
            }
        });
    }

    fn pointer_at(&self, _x: f32, _y: f32) -> Pointer {
        Pointer::Text
    }

    fn takes_keyboard(&self) -> bool {
        true
    }

    fn wants_text(&self) -> bool {
        true
    }

    fn key(&mut self, combo: &KeyCombo) -> ViewAction {
        if let Some(action) = Self::ide_shortcut(combo) {
            return action;
        }
        let m = combo.modifiers;
        // Maj+Page précédente/suivante, Maj+Début/Fin : historique (hors écran alternatif).
        if m.shift && !m.ctrl && !m.alt {
            let page = i32::from(self.grid_size().rows.max(2) - 1);
            let scroll = match combo.key {
                Key::Named(NamedKey::PageUp) => Some(page),
                Key::Named(NamedKey::PageDown) => Some(-page),
                Key::Named(NamedKey::Home) => Some(i32::MAX / 2),
                Key::Named(NamedKey::End) => Some(i32::MIN / 2),
                _ => None,
            };
            if let Some(lines) = scroll {
                let handled = self.with_session(|session| {
                    let emulator = session.emulator_mut();
                    if emulator.is_alternate_screen() {
                        return false;
                    }
                    emulator.scroll(lines);
                    true
                });
                if handled == Some(true) {
                    return ViewAction::Handled;
                }
            }
        }
        let Some(key) = term_key(combo.key) else {
            return ViewAction::Ignored;
        };
        let mods = KeyModifiers {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.ctrl,
        };
        match self.with_session(|session| session.key(key, mods)) {
            Some(true) => ViewAction::Handled,
            _ => ViewAction::Ignored,
        }
    }

    fn text(&mut self, text: &str) -> ViewAction {
        self.with_session(|session| session.text(text));
        ViewAction::Handled
    }

    fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
    }

    fn click(&mut self, x: f32, y: f32, clicks: u8) -> ViewAction {
        let event = self.mouse_event(MouseAction::Press(MouseButton::Left), x, y);
        let (line, column) = (event.line, event.column);
        let modifiers = self.modifiers;
        // Cmd+clic (macOS), Ctrl+clic ailleurs : suivre le lien sous la souris.
        let follow = if cfg!(target_os = "macos") {
            modifiers.meta
        } else {
            modifiers.ctrl
        };
        if follow
            && let Some(action) = self
                .with_session(|s| link_action(s, line, column))
                .flatten()
        {
            return action;
        }
        // Maj force la sélection, même si le programme demande la souris.
        let reported = !modifiers.shift && self.with_session(|s| s.mouse(event)) == Some(true);
        self.reporting_drag = reported;
        self.press = (!reported).then_some((line, column));
        if !reported {
            let kind = match clicks {
                2 => SelectionKind::Word,
                n if n >= 3 => SelectionKind::Line,
                _ if modifiers.alt => SelectionKind::Block,
                _ => SelectionKind::Simple,
            };
            self.with_session(|session| {
                let emulator = session.emulator_mut();
                emulator.clear_selection();
                if kind != SelectionKind::Simple {
                    emulator.start_selection(kind, line, column);
                }
            });
        }
        ViewAction::Handled
    }

    fn drag(&mut self, x: f32, y: f32) -> ViewAction {
        if self.reporting_drag {
            let event = self.mouse_event(MouseAction::Move, x, y);
            self.with_session(|session| session.mouse(event));
            return ViewAction::Handled;
        }
        let Some(press) = self.press else {
            return ViewAction::Ignored;
        };
        let (line, column) = self.cell_at(x, y);
        if (line, column) == press
            && !self
                .with_session(|s| s.emulator().has_selection())
                .unwrap_or(false)
        {
            return ViewAction::Handled;
        }
        let alt = self.modifiers.alt;
        self.with_session(|session| {
            let emulator = session.emulator_mut();
            if !emulator.has_selection() {
                let kind = if alt {
                    SelectionKind::Block
                } else {
                    SelectionKind::Simple
                };
                emulator.start_selection(kind, press.0, press.1);
            }
            emulator.update_selection(line, column);
        });
        ViewAction::Handled
    }

    fn release(&mut self, x: f32, y: f32) -> ViewAction {
        if self.reporting_drag {
            let event = self.mouse_event(MouseAction::Release(MouseButton::Left), x, y);
            self.with_session(|session| session.mouse(event));
        }
        self.reporting_drag = false;
        self.press = None;
        ViewAction::Handled
    }

    fn title(&self) -> Option<String> {
        let title = self.title.clone()?;
        Some(if self.exited {
            format!("{title} (terminé)")
        } else {
            title
        })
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
    use cupride_core::keymap::Platform;

    fn combo(text: &str) -> KeyCombo {
        let platform = if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Other
        };
        KeyCombo::parse(text, platform).unwrap()
    }

    #[test]
    fn raccourcis_gardes_par_l_ide() {
        assert_eq!(
            TerminalView::ide_shortcut(&combo("mod+shift+p")),
            Some(ViewAction::Ignored)
        );
        assert_eq!(TerminalView::ide_shortcut(&combo("ctrl+c")), None, "SIGINT");
        assert_eq!(TerminalView::ide_shortcut(&combo("escape")), None);
        assert_eq!(
            TerminalView::ide_shortcut(&combo("ctrl+tab")),
            Some(ViewAction::Ignored)
        );
        let copy = if cfg!(target_os = "macos") {
            "cmd+c"
        } else {
            "ctrl+shift+c"
        };
        assert_eq!(
            TerminalView::ide_shortcut(&combo(copy)),
            Some(ViewAction::Run("terminal copy".to_owned()))
        );
    }

    #[test]
    fn chemins_des_liens() {
        let dir = std::env::temp_dir().join("cupride-liens");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        assert_eq!(
            resolve_path("src/main.rs", Some(&dir)),
            Some(dir.join("src/main.rs"))
        );
        let absolute = dir.join("src/main.rs");
        assert_eq!(
            resolve_path(&absolute.to_string_lossy(), None),
            Some(absolute.clone())
        );
        assert_eq!(resolve_path("src/absent.rs", Some(&dir)), None);
    }

    #[test]
    fn palette_selon_le_fond() {
        let dark = Theme::default();
        let palette = terminal_palette(&dark);
        assert_eq!(palette.background, rgb(dark.background));
        assert_eq!(palette.foreground, rgb(dark.foreground));
    }

    /// Terminal sur un vrai shell : la grille est mise en forme, puis seules les lignes
    /// modifiées le sont de nouveau.
    #[cfg(unix)]
    #[test]
    fn seules_les_lignes_modifiees_sont_remises_en_forme() {
        let mut editor = cupride_core::Editor::new();
        editor.new_document();
        editor.execute("terminal new").unwrap();
        let panel = editor.active_panel().unwrap();
        let terminals = Terminals::shared(Waker::none());
        terminals.borrow_mut().set_launch(TerminalLaunch {
            shell: Shell::new(
                "/bin/sh",
                ["-c", "printf 'un\\ndeux\\n'; read x; echo trois; read y"],
            ),
            cwd: None,
            scrollback: 100,
        });
        let theme = Theme::default();
        let mut text = TextSystem::new();
        let mut view =
            TerminalView::new(panel, Rc::clone(&terminals), ViewSettings::default(), 1.0);
        view.set_bounds(Rect::new(0.0, 0.0, 600.0, 300.0));
        let cx = PanelContext {
            editor: &editor,
            panel,
            theme: &theme,
            focused: true,
            cursors_visible: true,
        };
        let wait = |view: &mut TerminalView, text: &mut TextSystem, needle: &str| {
            let start = Instant::now();
            while start.elapsed() < std::time::Duration::from_secs(20) {
                terminals.borrow_mut().poll();
                view.prepare(text, &cx);
                let screen = terminals
                    .borrow()
                    .get(panel)
                    .map(|s| s.emulator().screen_text())
                    .unwrap_or_default();
                if screen.contains(needle) {
                    return view.reshaped_rows();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("« {needle} » jamais affiché");
        };
        wait(&mut view, &mut text, "deux");
        // Rien de nouveau : aucune ligne remise en forme.
        view.prepare(&mut text, &cx);
        assert_eq!(view.reshaped_rows(), 0);
        assert!(view.title().is_some_and(|t| t.starts_with("sh")));
        // Une ligne de plus : seules les lignes touchées (saisie, « trois », curseur).
        assert_eq!(view.key(&combo("enter")), ViewAction::Handled);
        let reshaped = wait(&mut view, &mut text, "trois");
        let rows = usize::from(view.grid_size().rows);
        assert!(reshaped <= 4 && rows > 10, "{reshaped} lignes sur {rows}");
        // Sélection à la souris, puis copie.
        view.click(5.0, 5.0, 2);
        let selected = terminals
            .borrow()
            .get(panel)
            .and_then(|s| s.emulator().selection_text());
        assert_eq!(selected.as_deref(), Some("un"));
    }
}
