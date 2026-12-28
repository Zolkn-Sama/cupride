//! Émulation : la sortie du processus (texte et séquences d'échappement) interprétée par
//! `alacritty_terminal` dans une grille de cellules, avec son historique et l'écran alternatif.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{Match, RegexSearch};
use alacritty_terminal::term::{ClipboardType, Config, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape as AnsiCursorShape, Processor, StdSyncHandler};

use crate::color::{Palette, Rgb};
use crate::mouse::{MouseEvent, MouseMode, MouseState};
use crate::pty::Size;

/// Lignes d'historique gardées par défaut.
pub const DEFAULT_SCROLLBACK: usize = 10_000;

/// Ce que l'émulation demande en retour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Réponse à écrire au processus (position du curseur, attributs du terminal, couleur
    /// demandée…).
    Reply(Vec<u8>),
    /// Nouveau titre ; `None` : titre par défaut.
    Title(Option<String>),
    /// Sonnerie.
    Bell,
    /// Le programme copie `text` dans le presse-papiers (OSC 52) ; `primary` : sélection
    /// primaire.
    Copy {
        /// Sélection primaire (Linux) plutôt que presse-papiers.
        primary: bool,
        /// Texte copié.
        text: String,
    },
}

/// Soulignement d'une cellule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Underline {
    /// Pas de soulignement.
    #[default]
    None,
    /// Simple.
    Single,
    /// Double.
    Double,
    /// Ondulé.
    Curly,
    /// Pointillé.
    Dotted,
    /// Tirets.
    Dashed,
}

/// Cellule de la zone visible, couleurs résolues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// Caractère ; espace pour une cellule vide ou la seconde moitié d'un caractère large.
    pub c: char,
    /// Caractères combinants qui suivent `c` (accents, sélecteurs de variante, ZWJ…).
    pub combining: Vec<char>,
    /// Couleur du texte (inversion et texte caché déjà appliqués).
    pub fg: Rgb,
    /// Couleur du fond.
    pub bg: Rgb,
    /// Le fond est celui du terminal (rien à dessiner).
    pub default_bg: bool,
    /// Gras.
    pub bold: bool,
    /// Italique.
    pub italic: bool,
    /// Soulignement.
    pub underline: Underline,
    /// Couleur du soulignement, si le programme en donne une.
    pub underline_color: Option<Rgb>,
    /// Barré.
    pub strikeout: bool,
    /// Caractère large (deux colonnes) : la cellule suivante est sa seconde moitié.
    pub wide: bool,
    /// Seconde moitié d'un caractère large, ou place laissée en fin de ligne : rien à dessiner.
    pub spacer: bool,
    /// Dans la sélection.
    pub selected: bool,
    /// Dans l'occurrence trouvée par la recherche.
    pub matched: bool,
}

/// Forme du curseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    /// Pavé.
    Block,
    /// Soulignement.
    Underline,
    /// Barre verticale.
    Beam,
    /// Pavé creux (terminal sans le focus).
    HollowBlock,
}

/// Curseur du terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// Ligne de la zone visible.
    pub line: usize,
    /// Colonne.
    pub column: usize,
    /// Forme ; `None` : caché (par le programme, ou hors de la zone en remontant l'historique).
    pub shape: Option<CursorShape>,
    /// Couleur, si le thème ou le programme en donne une.
    pub color: Option<Rgb>,
}

/// Lignes à redessiner depuis le dernier appel à [`Emulator::take_damage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Damage {
    /// Toute la zone.
    Full,
    /// Ces lignes seulement, de la colonne `left` à `right` comprises.
    Lines(Vec<LineDamage>),
}

/// Partie d'une ligne à redessiner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineDamage {
    /// Ligne de la zone visible.
    pub line: usize,
    /// Première colonne.
    pub left: usize,
    /// Dernière colonne.
    pub right: usize,
}

/// Taille de la grille, pour `alacritty_terminal`.
#[derive(Debug, Clone, Copy)]
struct GridSize {
    lines: usize,
    columns: usize,
}

impl GridSize {
    fn new(size: Size) -> Self {
        Self {
            lines: usize::from(size.rows.max(1)),
            columns: usize::from(size.cols.max(1)),
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// Événements de `alacritty_terminal`, relevés après chaque interprétation.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<TermEvent>>>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

/// Émulateur de terminal : grille, historique, modes du programme.
pub struct Emulator {
    term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    listener: Listener,
    palette: Palette,
    mouse: MouseState,
    size: Size,
    /// Tout est à redessiner (palette, focus), en plus des lignes modifiées.
    full_damage: bool,
    /// Recherche en cours : motif, automate, occurrence affichée.
    search: Option<Search>,
}

/// Recherche dans la sortie.
struct Search {
    pattern: String,
    regex: RegexSearch,
    found: Option<Match>,
}

/// Unité de la sélection à la souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// Caractère par caractère (clic simple).
    Simple,
    /// Mot par mot (double clic).
    Word,
    /// Ligne par ligne (triple clic).
    Line,
    /// Rectangle (Alt+glisser).
    Block,
}

/// Motif de recherche invalide.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("motif de recherche invalide : {0}")]
pub struct FindError(String);

impl std::fmt::Debug for Emulator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Emulator")
            .field("size", &self.size)
            .field("alternate_screen", &self.is_alternate_screen())
            .finish_non_exhaustive()
    }
}

impl Emulator {
    /// Émulateur de taille `size`, gardant `scrollback` lignes d'historique.
    pub fn new(size: Size, scrollback: usize) -> Self {
        let listener = Listener::default();
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        let mut term = Term::new(config, &GridSize::new(size), listener.clone());
        // Un terminal ouvert a le focus ; l'interface le retire avec `set_focus`.
        term.is_focused = true;
        Self {
            term,
            parser: Processor::new(),
            listener,
            palette: Palette::default(),
            mouse: MouseState::default(),
            size,
            full_damage: false,
            search: None,
        }
    }

    /// Interprète la sortie du processus. Les réponses et demandes qui en découlent sont
    /// renvoyées : [`Effect::Reply`] est à écrire au processus.
    pub fn advance(&mut self, bytes: &[u8]) -> Vec<Effect> {
        self.parser.advance(&mut self.term, bytes);
        self.effects()
    }

    /// Fin d'une mise à jour synchronisée (mode 2026) : l'affichage est retenu jusqu'à sa fin,
    /// ou jusqu'à cette échéance.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Échéance de la mise à jour synchronisée passée : la sortie retenue est appliquée.
    pub fn flush_sync(&mut self) -> Vec<Effect> {
        if self.sync_deadline().is_some_and(|d| d <= Instant::now()) {
            self.parser.stop_sync(&mut self.term);
        }
        self.effects()
    }

    /// Nouvelle taille (à transmettre aussi au processus avec [`crate::Pty::resize`]).
    pub fn resize(&mut self, size: Size) {
        if size != self.size {
            self.term.resize(GridSize::new(size));
            self.size = size;
        }
    }

    /// Taille actuelle.
    pub fn size(&self) -> Size {
        self.size
    }

    /// Couleurs de base (thème).
    pub fn set_palette(&mut self, palette: Palette) {
        if palette != self.palette {
            self.palette = palette;
            self.full_damage = true;
        }
    }

    /// Couleurs de base.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Le programme est sur l'écran alternatif (vim, htop, less…) : pas d'historique.
    pub fn is_alternate_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Ce que le programme demande de la souris.
    pub fn mouse_mode(&self) -> MouseMode {
        MouseMode::from_term(*self.term.mode())
    }

    /// Le programme veut les collages entourés de marqueurs (mode 2004).
    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Flèches au format application (`ESC O A` plutôt que `ESC [ A`, mode 1).
    pub fn application_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    /// Le programme veut savoir quand le terminal gagne ou perd le focus (mode 1004).
    pub fn focus_reporting(&self) -> bool {
        self.term.mode().contains(TermMode::FOCUS_IN_OUT)
    }

    /// Le terminal gagne ou perd le focus : curseur creux sans le focus, et `ESC [ I` ou
    /// `ESC [ O` à envoyer au processus s'il le demande.
    pub fn set_focus(&mut self, focused: bool) -> Option<Vec<u8>> {
        if self.term.is_focused == focused {
            return None;
        }
        self.term.is_focused = focused;
        self.full_damage = true;
        self.focus_reporting().then(|| {
            if focused {
                b"\x1b[I".to_vec()
            } else {
                b"\x1b[O".to_vec()
            }
        })
    }

    /// Octets à envoyer au processus pour un événement de la souris, s'il la demande (ou des
    /// flèches pour la molette sur l'écran alternatif). `None` : la souris reste à l'interface
    /// (sélection, défilement de l'historique).
    pub fn mouse(&mut self, event: MouseEvent) -> Option<Vec<u8>> {
        self.mouse.encode(*self.term.mode(), event)
    }

    /// Remonte (positif) ou redescend dans l'historique de `lines` lignes.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    /// Revient en bas de l'historique (à la frappe, par exemple).
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Lignes de l'historique au-dessus de la zone visible : 0 en bas.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Lignes d'historique disponibles au-dessus de l'écran.
    pub fn history_len(&self) -> usize {
        self.term.grid().history_size()
    }

    /// Lignes à redessiner depuis le dernier appel.
    pub fn take_damage(&mut self) -> Damage {
        let full = std::mem::take(&mut self.full_damage);
        let damage = match self.term.damage() {
            _ if full => Damage::Full,
            TermDamage::Full => Damage::Full,
            TermDamage::Partial(lines) => Damage::Lines(
                lines
                    .map(|l| LineDamage {
                        line: l.line,
                        left: l.left,
                        right: l.right,
                    })
                    .collect(),
            ),
        };
        self.term.reset_damage();
        damage
    }

    /// Point de la grille pour une cellule de la zone visible.
    fn grid_point(&self, line: usize, column: usize) -> Point {
        let grid = self.term.grid();
        let line = line.min(grid.screen_lines().saturating_sub(1));
        Point::new(
            Line(line as i32 - grid.display_offset() as i32),
            Column(column.min(grid.columns().saturating_sub(1))),
        )
    }

    /// Commence une sélection à la cellule (`line`, `column`) de la zone visible.
    pub fn start_selection(&mut self, kind: SelectionKind, line: usize, column: usize) {
        let ty = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
            SelectionKind::Block => SelectionType::Block,
        };
        let point = self.grid_point(line, column);
        self.term.selection = Some(Selection::new(ty, point, Side::Left));
        self.full_damage = true;
    }

    /// Prolonge la sélection jusqu'à la cellule (`line`, `column`), comprise.
    pub fn update_selection(&mut self, line: usize, column: usize) {
        let point = self.grid_point(line, column);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, Side::Right);
            self.full_damage = true;
        }
    }

    /// Une sélection est commencée.
    pub fn has_selection(&self) -> bool {
        self.term.selection.is_some()
    }

    /// Efface la sélection.
    pub fn clear_selection(&mut self) {
        if self.term.selection.take().is_some() {
            self.full_damage = true;
        }
    }

    /// Texte sélectionné, s'il y en a.
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Cherche `pattern` dans la sortie et l'historique (sans tenir compte de la casse si le
    /// motif est en minuscules), vers le haut (`backward`) ou le bas depuis l'occurrence
    /// affichée, et fait défiler jusqu'à l'occurrence trouvée. `Ok(false)` : aucune occurrence.
    pub fn find(&mut self, pattern: &str, backward: bool) -> Result<bool, FindError> {
        if pattern.is_empty() {
            self.clear_search();
            return Ok(false);
        }
        if self.search.as_ref().is_none_or(|s| s.pattern != pattern) {
            let mut regex = String::new();
            if !pattern.chars().any(char::is_uppercase) {
                regex.push_str("(?i)");
            }
            regex.push_str(&escape_regex(pattern));
            let compiled = RegexSearch::new(&regex).map_err(|e| FindError(e.to_string()))?;
            self.search = Some(Search {
                pattern: pattern.to_owned(),
                regex: compiled,
                found: None,
            });
        }
        let direction = if backward {
            Direction::Left
        } else {
            Direction::Right
        };
        let grid = self.term.grid();
        let Some(search) = &mut self.search else {
            return Ok(false);
        };
        // Depuis l'occurrence affichée ; la première fois, depuis le curseur (vers le haut) ou
        // le haut de l'historique (vers le bas).
        let columns = grid.columns();
        let top = Line(-(grid.history_size() as i32));
        let bottom = Line(grid.screen_lines() as i32 - 1);
        // Cellule voisine, en passant d'une ligne à l'autre (et d'un bout à l'autre).
        let step = |point: Point, forward: bool| -> Point {
            if forward {
                if point.column.0 + 1 < columns {
                    Point::new(point.line, point.column + 1)
                } else if point.line < bottom {
                    Point::new(point.line + 1, Column(0))
                } else {
                    Point::new(top, Column(0))
                }
            } else if point.column.0 > 0 {
                Point::new(point.line, point.column - 1)
            } else if point.line > top {
                Point::new(point.line - 1, Column(columns - 1))
            } else {
                Point::new(bottom, Column(columns - 1))
            }
        };
        // Depuis la cellule qui suit (ou précède) l'occurrence affichée, celle-ci comprise.
        let (origin, side) = match (&search.found, backward) {
            (Some(found), true) => (step(*found.start(), false), Side::Right),
            (Some(found), false) => (step(*found.end(), true), Side::Left),
            (None, true) => (grid.cursor.point, Side::Right),
            (None, false) => (Point::new(top, Column(0)), Side::Left),
        };
        let found = self
            .term
            .search_next(&mut search.regex, origin, direction, side, None);
        search.found = found.clone();
        self.full_damage = true;
        match found {
            Some(found) => {
                self.term.scroll_to_point(*found.start());
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Texte cherché en cours.
    pub fn search_pattern(&self) -> Option<&str> {
        self.search.as_ref().map(|s| s.pattern.as_str())
    }

    /// Arrête la recherche : plus d'occurrence en surbrillance.
    pub fn clear_search(&mut self) {
        if self.search.take().is_some() {
            self.full_damage = true;
        }
    }

    /// Efface l'historique et l'écran (le programme garde la main ; le shell réaffiche son
    /// invite à la prochaine ligne).
    pub fn clear(&mut self) {
        // Comme `clear` : curseur en haut (H), écran (2J, qui le pousse dans l'historique), puis
        // historique (3J).
        self.parser.advance(&mut self.term, b"\x1b[H\x1b[2J\x1b[3J");
        self.term.selection = None;
        self.search = None;
        self.full_damage = true;
        self.effects();
    }

    /// Ligne `line` de la zone visible.
    pub fn row(&self, line: usize) -> Vec<Cell> {
        let grid = self.term.grid();
        let colors = self.term.colors();
        let offset = grid.display_offset() as i32;
        let grid_line = Line(line as i32 - offset);
        let row = &grid[grid_line];
        let selection = self
            .term
            .selection
            .as_ref()
            .and_then(|s| s.to_range(&self.term));
        let found = self.search.as_ref().and_then(|s| s.found.clone());
        (0..grid.columns())
            .map(|column| {
                let point = Point::new(grid_line, Column(column));
                let cell = &row[Column(column)];
                let flags = cell.flags;
                let mut fg = self.palette.resolve(colors, cell.fg);
                let mut bg = self.palette.resolve(colors, cell.bg);
                let mut default_bg = cell.bg
                    == alacritty_terminal::vte::ansi::Color::Named(
                        alacritty_terminal::vte::ansi::NamedColor::Background,
                    )
                    && colors[alacritty_terminal::vte::ansi::NamedColor::Background].is_none();
                if flags.contains(Flags::DIM) {
                    fg = Rgb::new(
                        (u16::from(fg.r) * 2 / 3) as u8,
                        (u16::from(fg.g) * 2 / 3) as u8,
                        (u16::from(fg.b) * 2 / 3) as u8,
                    );
                }
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                    default_bg = false;
                }
                if flags.contains(Flags::HIDDEN) {
                    fg = bg;
                }
                let spacer =
                    flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
                Cell {
                    c: if spacer { ' ' } else { cell.c },
                    combining: cell.zerowidth().map(<[char]>::to_vec).unwrap_or_default(),
                    fg,
                    bg,
                    default_bg,
                    bold: flags.contains(Flags::BOLD),
                    italic: flags.contains(Flags::ITALIC),
                    underline: underline(flags),
                    underline_color: cell
                        .underline_color()
                        .map(|c| self.palette.resolve(colors, c)),
                    strikeout: flags.contains(Flags::STRIKEOUT),
                    wide: flags.contains(Flags::WIDE_CHAR),
                    spacer,
                    selected: selection.as_ref().is_some_and(|s| s.contains(point)),
                    matched: found.as_ref().is_some_and(|m| m.contains(&point)),
                }
            })
            .collect()
    }

    /// Lien (adresse, chemin avec ligne) sous la cellule (`line`, `column`) de la zone visible.
    pub fn link_at(&self, line: usize, column: usize) -> Option<crate::links::Link> {
        if line >= self.term.screen_lines() {
            return None;
        }
        // Texte de la ligne, et indice du caractère de chaque colonne.
        let mut text = String::new();
        let mut index = None;
        let mut count: usize = 0;
        for (col, cell) in self.row(line).into_iter().enumerate() {
            if cell.spacer {
                if col == column {
                    index = count.checked_sub(1);
                }
                continue;
            }
            if col == column {
                index = Some(count);
            }
            text.push(cell.c);
            count += 1;
            for c in cell.combining {
                text.push(c);
                count += 1;
            }
        }
        crate::links::link_at(&text, index?)
    }

    /// Texte de la ligne `line` de la zone visible, sans les espaces de fin.
    pub fn row_text(&self, line: usize) -> String {
        let mut text = String::new();
        for cell in self.row(line).into_iter().filter(|c| !c.spacer) {
            text.push(cell.c);
            text.extend(cell.combining);
        }
        text.trim_end().to_owned()
    }

    /// Toute la sortie, historique compris ; les lignes repliées par la largeur sont
    /// recollées.
    pub fn all_text(&self) -> String {
        let grid = self.term.grid();
        let top = Point::new(Line(-(grid.history_size() as i32)), Column(0));
        let bottom = Point::new(
            Line(grid.screen_lines() as i32 - 1),
            Column(grid.columns().saturating_sub(1)),
        );
        self.term.bounds_to_string(top, bottom)
    }

    /// Texte de toute la zone visible, une ligne par ligne de la grille.
    pub fn screen_text(&self) -> String {
        (0..self.term.screen_lines())
            .map(|line| self.row_text(line))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Curseur, en coordonnées de la zone visible.
    pub fn cursor(&self) -> Cursor {
        let content = self.term.renderable_content();
        let point = content.cursor.point;
        let line = point.line.0 + content.display_offset as i32;
        let visible = (0..self.term.screen_lines() as i32).contains(&line);
        let shape = match content.cursor.shape {
            _ if !visible => None,
            AnsiCursorShape::Hidden => None,
            _ if !self.term.is_focused => Some(CursorShape::HollowBlock),
            AnsiCursorShape::Block => Some(CursorShape::Block),
            AnsiCursorShape::Underline => Some(CursorShape::Underline),
            AnsiCursorShape::Beam => Some(CursorShape::Beam),
            AnsiCursorShape::HollowBlock => Some(CursorShape::HollowBlock),
        };
        Cursor {
            line: line.max(0) as usize,
            column: point.column.0,
            shape,
            color: self.palette.cursor(self.term.colors()),
        }
    }

    /// Demandes de `alacritty_terminal` changées en [`Effect`], les réponses calculées ici.
    fn effects(&mut self) -> Vec<Effect> {
        let events = std::mem::take(
            &mut *self
                .listener
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        events
            .into_iter()
            .filter_map(|event| match event {
                TermEvent::PtyWrite(text) => Some(Effect::Reply(text.into_bytes())),
                TermEvent::ColorRequest(index, format) => {
                    let rgb = self.palette.indexed(self.term.colors(), index);
                    Some(Effect::Reply(format(rgb.into()).into_bytes()))
                }
                TermEvent::TextAreaSizeRequest(format) => {
                    let size = WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.cols,
                        cell_width: self.size.cell_width,
                        cell_height: self.size.cell_height,
                    };
                    Some(Effect::Reply(format(size).into_bytes()))
                }
                TermEvent::Title(title) => Some(Effect::Title(Some(title))),
                TermEvent::ResetTitle => Some(Effect::Title(None)),
                TermEvent::Bell => Some(Effect::Bell),
                TermEvent::ClipboardStore(kind, text) => Some(Effect::Copy {
                    primary: kind == ClipboardType::Selection,
                    text,
                }),
                // Lecture du presse-papiers par le programme : refusée (OSC 52 en copie
                // seulement), comme le fait Alacritty par défaut.
                TermEvent::ClipboardLoad(..)
                | TermEvent::MouseCursorDirty
                | TermEvent::CursorBlinkingChange
                | TermEvent::Wakeup
                | TermEvent::Exit
                | TermEvent::ChildExit(_) => None,
            })
            .collect()
    }
}

/// Motif littéral pour l'expression régulière de la recherche.
fn escape_regex(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

fn underline(flags: Flags) -> Underline {
    if flags.contains(Flags::DOUBLE_UNDERLINE) {
        Underline::Double
    } else if flags.contains(Flags::UNDERCURL) {
        Underline::Curly
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        Underline::Dotted
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        Underline::Dashed
    } else if flags.contains(Flags::UNDERLINE) {
        Underline::Single
    } else {
        Underline::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mouse::{Modifiers, MouseAction, MouseButton};

    fn emulator() -> Emulator {
        Emulator::new(Size::new(5, 20), 100)
    }

    #[test]
    fn texte_et_retours_a_la_ligne() {
        let mut term = emulator();
        term.advance(b"bonjour\r\nle monde");
        assert_eq!(term.row_text(0), "bonjour");
        assert_eq!(term.row_text(1), "le monde");
        let cursor = term.cursor();
        assert_eq!((cursor.line, cursor.column), (1, 8));
        assert_eq!(cursor.shape, Some(CursorShape::Block));
    }

    #[test]
    fn unicode_large_et_combinant() {
        let mut term = emulator();
        term.advance("日本 e\u{301}".as_bytes());
        let row = term.row(0);
        assert_eq!(row[0].c, '日');
        assert!(row[0].wide);
        assert!(row[1].spacer);
        assert_eq!(row[5].c, 'e');
        assert_eq!(row[5].combining, ['\u{301}']);
        assert_eq!(term.row_text(0), "日本 e\u{301}");
    }

    #[test]
    fn couleurs_16_256_et_24_bits() {
        let mut term = emulator();
        term.advance(b"\x1b[31ma\x1b[38;5;196mb\x1b[38;2;1;2;3;48;2;4;5;6mc\x1b[0md");
        let row = term.row(0);
        let palette = Palette::default();
        assert_eq!(row[0].fg, palette.ansi[1]);
        assert_eq!(row[1].fg, Rgb::new(255, 0, 0));
        assert_eq!(
            (row[2].fg, row[2].bg),
            (Rgb::new(1, 2, 3), Rgb::new(4, 5, 6))
        );
        assert!(!row[2].default_bg);
        assert_eq!(row[3].fg, palette.foreground);
        assert!(row[3].default_bg);
    }

    #[test]
    fn attributs() {
        let mut term = emulator();
        term.advance(b"\x1b[1;3;4ma\x1b[0;7mb\x1b[0;9;4:3mc\x1b[0;2md");
        let row = term.row(0);
        assert!(row[0].bold && row[0].italic);
        assert_eq!(row[0].underline, Underline::Single);
        let palette = Palette::default();
        assert_eq!(
            (row[1].fg, row[1].bg),
            (palette.background, palette.foreground)
        );
        assert!(row[2].strikeout);
        assert_eq!(row[2].underline, Underline::Curly);
        assert_ne!(row[3].fg, palette.foreground);
    }

    #[test]
    fn ecran_alternatif() {
        let mut term = emulator();
        term.advance(b"principal");
        assert!(!term.is_alternate_screen());
        term.advance(b"\x1b[?1049h\x1b[Hvim");
        assert!(term.is_alternate_screen());
        assert_eq!(term.row_text(0), "vim");
        term.advance(b"\x1b[?1049l");
        assert!(!term.is_alternate_screen());
        assert_eq!(term.row_text(0), "principal");
    }

    #[test]
    fn historique() {
        let mut term = emulator();
        for i in 0..10 {
            term.advance(format!("ligne {i}\r\n").as_bytes());
        }
        assert_eq!(term.history_len(), 6);
        assert_eq!(term.row_text(0), "ligne 6");
        term.scroll(3);
        assert_eq!(term.display_offset(), 3);
        assert_eq!(term.row_text(0), "ligne 3");
        assert_eq!(term.cursor().shape, None, "curseur hors de la zone");
        term.scroll_to_bottom();
        assert_eq!(term.row_text(0), "ligne 6");
    }

    #[test]
    fn reponses_au_processus() {
        let mut term = emulator();
        term.advance(b"ab");
        // Position du curseur (ConPTY l'attend au démarrage), attributs du terminal.
        assert_eq!(
            term.advance(b"\x1b[6n"),
            [Effect::Reply(b"\x1b[1;3R".to_vec())]
        );
        let effects = term.advance(b"\x1b[c");
        assert!(matches!(&effects[..], [Effect::Reply(r)] if r.starts_with(b"\x1b[?")));
        // Couleur du fond demandée (OSC 11).
        let effects = term.advance(b"\x1b]11;?\x07");
        assert_eq!(
            effects,
            [Effect::Reply(b"\x1b]11;rgb:0000/0000/0000\x07".to_vec())]
        );
    }

    #[test]
    fn titre_sonnerie_et_copie() {
        let mut term = emulator();
        assert_eq!(
            term.advance(b"\x1b]2;cargo build\x07\x07"),
            [Effect::Title(Some("cargo build".to_owned())), Effect::Bell]
        );
        assert_eq!(
            term.advance(b"\x1b]52;c;Ym9uam91cg==\x07"),
            [Effect::Copy {
                primary: false,
                text: "bonjour".to_owned()
            }]
        );
    }

    #[test]
    fn souris_demandee_par_le_programme() {
        let mut term = emulator();
        let click = MouseEvent {
            action: MouseAction::Press(MouseButton::Left),
            line: 1,
            column: 2,
            modifiers: Modifiers::default(),
        };
        assert_eq!(term.mouse_mode(), MouseMode::None);
        assert_eq!(term.mouse(click), None);
        term.advance(b"\x1b[?1002h\x1b[?1006h");
        assert_eq!(term.mouse_mode(), MouseMode::Drag);
        assert_eq!(term.mouse(click), Some(b"\x1b[<0;3;2M".to_vec()));
        term.advance(b"\x1b[?1002l");
        assert_eq!(term.mouse_mode(), MouseMode::None);
    }

    #[test]
    fn modes_du_programme() {
        let mut term = emulator();
        assert!(!term.bracketed_paste() && !term.application_cursor());
        term.advance(b"\x1b[?2004h\x1b[?1h\x1b[?1004h");
        assert!(term.bracketed_paste() && term.application_cursor());
        assert_eq!(term.set_focus(false), Some(b"\x1b[O".to_vec()));
        assert_eq!(term.cursor().shape, Some(CursorShape::HollowBlock));
        assert_eq!(term.set_focus(true), Some(b"\x1b[I".to_vec()));
        assert_eq!(term.set_focus(true), None);
        term.advance(b"\x1b[?25l");
        assert_eq!(term.cursor().shape, None);
    }

    #[test]
    fn redimensionnement() {
        let mut term = emulator();
        term.advance(b"0123456789abcdefghij");
        term.resize(Size::new(3, 10));
        assert_eq!(term.size(), Size::new(3, 10));
        assert_eq!(term.row(0).len(), 10);
        // Ligne trop longue repliée sur deux lignes, le début passé dans l'historique pour
        // garder le curseur à l'écran.
        assert_eq!(term.row_text(0), "abcdefghij");
        assert_eq!(term.history_len(), 1);
        term.scroll(1);
        assert_eq!(term.row_text(0), "0123456789");
    }

    #[test]
    fn zones_modifiees() {
        let mut term = emulator();
        assert_eq!(term.take_damage(), Damage::Full);
        term.advance(b"\x1b[3;5Hx");
        let Damage::Lines(lines) = term.take_damage() else {
            panic!("seules quelques lignes ont changé");
        };
        assert!(
            lines
                .iter()
                .any(|l| l.line == 2 && l.left <= 4 && l.right >= 4)
        );
        assert!(
            lines.iter().all(|l| l.line == 0 || l.line == 2),
            "{lines:?}"
        );
    }

    #[test]
    fn palette_du_theme() {
        let mut term = emulator();
        term.advance(b"\x1b[32ma");
        let mut palette = Palette::default();
        palette.ansi[2] = Rgb::hex(0x123456);
        palette.cursor = Some(Rgb::hex(0xff8800));
        term.set_palette(palette);
        assert_eq!(term.row(0)[0].fg, Rgb::hex(0x123456));
        assert_eq!(term.cursor().color, Some(Rgb::hex(0xff8800)));
        assert_eq!(term.take_damage(), Damage::Full);
    }

    #[test]
    fn selection_et_copie() {
        let mut term = emulator();
        term.advance(b"bonjour le monde\r\nsuite");
        term.start_selection(SelectionKind::Simple, 0, 8);
        term.update_selection(0, 9);
        assert_eq!(term.selection_text().as_deref(), Some("le"));
        let row = term.row(0);
        assert!(row[8].selected && row[9].selected && !row[10].selected);
        term.start_selection(SelectionKind::Word, 0, 2);
        assert_eq!(term.selection_text().as_deref(), Some("bonjour"));
        term.start_selection(SelectionKind::Line, 1, 0);
        assert_eq!(term.selection_text().as_deref(), Some("suite\n"));
        term.clear_selection();
        assert_eq!(term.selection_text(), None);
    }

    #[test]
    fn recherche_dans_l_historique() {
        let mut term = emulator();
        for i in 0..12 {
            term.advance(format!("ligne {i} erreur:{i}\r\n").as_bytes());
        }
        // Vers le haut depuis le curseur : la dernière occurrence.
        assert_eq!(term.find("erreur:1", true), Ok(true));
        let visible = |term: &Emulator| {
            (0..5)
                .find(|&l| term.row(l).iter().any(|c| c.matched))
                .map(|l| term.row_text(l))
        };
        assert_eq!(visible(&term).as_deref(), Some("ligne 11 erreur:11"));
        assert_eq!(term.find("erreur:1", true), Ok(true));
        assert_eq!(visible(&term).as_deref(), Some("ligne 10 erreur:10"));
        assert_eq!(term.find("erreur:1", true), Ok(true));
        assert_eq!(visible(&term).as_deref(), Some("ligne 1 erreur:1"));
        assert!(term.display_offset() > 0, "occurrence dans l'historique");
        // Casse ignorée pour un motif en minuscules, respectée sinon ; caractères spéciaux
        // littéraux.
        assert_eq!(term.find("LIGNE 3", false), Ok(false));
        assert_eq!(term.find("Erreur:3", false), Ok(false));
        assert_eq!(term.find("ERREUR".to_lowercase().as_str(), false), Ok(true));
        assert_eq!(term.find("erreur:(", false), Ok(false));
        assert_eq!(term.find("introuvable", true), Ok(false));
        term.clear_search();
        assert_eq!(term.search_pattern(), None);
    }

    #[test]
    fn lien_sous_une_cellule() {
        let mut term = Emulator::new(Size::new(3, 60), 0);
        term.advance("日本 voir https://a.org — src/lib.rs:4:2".as_bytes());
        // « 日 » et « 本 » prennent deux colonnes chacun.
        assert_eq!(
            term.link_at(0, 12),
            Some(crate::links::Link::Url("https://a.org".to_owned()))
        );
        assert!(matches!(
            term.link_at(0, 30),
            Some(crate::links::Link::Path {
                line: 4,
                column: Some(2),
                ..
            })
        ));
        assert_eq!(term.link_at(0, 2), None);
        assert_eq!(term.link_at(9, 0), None);
    }

    #[test]
    fn effacer() {
        let mut term = emulator();
        for i in 0..10 {
            term.advance(format!("ligne {i}\r\n").as_bytes());
        }
        term.clear();
        assert_eq!(term.history_len(), 0);
        assert_eq!(term.screen_text().trim(), "");
    }

    #[test]
    fn mise_a_jour_synchronisee() {
        let mut term = emulator();
        term.advance(b"\x1b[?2026hretenu");
        assert!(term.sync_deadline().is_some());
        assert_eq!(term.row_text(0), "");
        term.advance(b"\x1b[?2026l");
        assert_eq!(term.row_text(0), "retenu");
        assert!(term.sync_deadline().is_none());
    }
}
