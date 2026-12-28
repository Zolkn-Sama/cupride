//! Souris dans le terminal : rapports envoyés aux programmes qui la demandent (vim, htop…), aux
//! formats normal (X10), UTF-8 et SGR ; molette changée en flèches sur l'écran alternatif.

use alacritty_terminal::term::TermMode;

/// Bouton de la souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    /// Bouton gauche.
    Left,
    /// Bouton du milieu.
    Middle,
    /// Bouton droit.
    Right,
}

impl MouseButton {
    fn code(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Middle => 1,
            Self::Right => 2,
        }
    }
}

/// Touches de modification tenues pendant l'action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    /// Maj.
    pub shift: bool,
    /// Alt (Option sous macOS).
    pub alt: bool,
    /// Ctrl.
    pub ctrl: bool,
}

impl Modifiers {
    fn code(self) -> u8 {
        u8::from(self.shift) * 4 + u8::from(self.alt) * 8 + u8::from(self.ctrl) * 16
    }
}

/// Action de la souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    /// Bouton enfoncé.
    Press(MouseButton),
    /// Bouton relâché.
    Release(MouseButton),
    /// Déplacement (bouton tenu ou non).
    Move,
    /// Molette, en lignes : positif vers le haut.
    Scroll(i32),
}

/// Événement de la souris sur une cellule de la zone visible (ligne et colonne à partir de 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    /// Action.
    pub action: MouseAction,
    /// Ligne de la zone visible.
    pub line: usize,
    /// Colonne.
    pub column: usize,
    /// Touches de modification.
    pub modifiers: Modifiers,
}

/// Ce que le programme a demandé de la souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseMode {
    /// Rien : la souris sélectionne et fait défiler l'historique.
    None,
    /// Clics et molette (mode 1000).
    Click,
    /// Clics, molette et déplacements bouton tenu (mode 1002).
    Drag,
    /// Clics, molette et tous les déplacements (mode 1003).
    Motion,
}

impl MouseMode {
    pub(crate) fn from_term(mode: TermMode) -> Self {
        if mode.contains(TermMode::MOUSE_MOTION) {
            Self::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            Self::Drag
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            Self::Click
        } else {
            Self::None
        }
    }
}

/// Molette : au plus tant de rapports par événement.
const MAX_SCROLL_REPORTS: i32 = 50;

/// État de la souris entre deux événements.
#[derive(Debug, Default)]
pub(crate) struct MouseState {
    /// Bouton tenu.
    held: Option<MouseButton>,
    /// Dernière cellule signalée par un déplacement : pas de rapport sans changement de cellule.
    last_motion: Option<(usize, usize)>,
}

impl MouseState {
    /// Octets à envoyer au programme pour `event`, ou `None` si le programme ne demande pas la
    /// souris (l'interface la garde alors pour elle).
    pub(crate) fn encode(&mut self, mode: TermMode, event: MouseEvent) -> Option<Vec<u8>> {
        let mouse_mode = MouseMode::from_term(mode);
        match event.action {
            MouseAction::Press(button) => self.held = Some(button),
            MouseAction::Release(button) if self.held == Some(button) => self.held = None,
            _ => {}
        }
        if mouse_mode == MouseMode::None {
            return alternate_scroll(mode, event);
        }
        let modifiers = event.modifiers.code();
        let report = |code: u8, pressed: bool| report(mode, code, pressed, event);
        match event.action {
            MouseAction::Press(button) => {
                self.last_motion = None;
                report(button.code() + modifiers, true)
            }
            MouseAction::Release(button) => {
                // Format normal : le relâchement ne dit pas quel bouton.
                let code = if mode.contains(TermMode::SGR_MOUSE) {
                    button.code()
                } else {
                    3
                };
                report(code + modifiers, false)
            }
            MouseAction::Move => {
                let cell = (event.line, event.column);
                if self.last_motion == Some(cell) {
                    return None;
                }
                let code = match (mouse_mode, self.held) {
                    (MouseMode::Motion | MouseMode::Drag, Some(button)) => button.code(),
                    (MouseMode::Motion, None) => 3,
                    _ => return None,
                };
                self.last_motion = Some(cell);
                report(code + 32 + modifiers, true)
            }
            MouseAction::Scroll(0) => None,
            MouseAction::Scroll(lines) => {
                let code = if lines > 0 { 64 } else { 65 };
                let one = report(code + modifiers, true)?;
                Some(one.repeat(lines.unsigned_abs().min(MAX_SCROLL_REPORTS as u32) as usize))
            }
        }
    }
}

/// Rapport d'un événement au format SGR (`ESC [ < b ; x ; y M`), sinon UTF-8 ou normal
/// (`ESC [ M b x y`, positions limitées à 223, ou 2015 en UTF-8).
fn report(mode: TermMode, code: u8, pressed: bool, event: MouseEvent) -> Option<Vec<u8>> {
    let (column, line) = (event.column + 1, event.line + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{column};{line}{end}").into_bytes());
    }
    let mut bytes = b"\x1b[M".to_vec();
    bytes.push(32 + code);
    for position in [column, line] {
        let value = 32 + position;
        if mode.contains(TermMode::UTF8_MOUSE) {
            let c = u32::try_from(value)
                .ok()
                .filter(|&v| v < 0x800)
                .and_then(char::from_u32)?;
            let mut buffer = [0; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
        } else {
            bytes.push(u8::try_from(value).ok()?);
        }
    }
    Some(bytes)
}

/// Molette sur l'écran alternatif (mode 1007) d'un programme qui ne demande pas la souris
/// (less, man…) : flèches haut et bas.
fn alternate_scroll(mode: TermMode, event: MouseEvent) -> Option<Vec<u8>> {
    let MouseAction::Scroll(lines) = event.action else {
        return None;
    };
    if lines == 0 || !mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        return None;
    }
    let prefix = if mode.contains(TermMode::APP_CURSOR) {
        "\x1bO"
    } else {
        "\x1b["
    };
    let arrow = if lines > 0 { 'A' } else { 'B' };
    let count = lines.unsigned_abs().min(MAX_SCROLL_REPORTS as u32) as usize;
    Some(format!("{prefix}{arrow}").repeat(count).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(action: MouseAction, line: usize, column: usize) -> MouseEvent {
        MouseEvent {
            action,
            line,
            column,
            modifiers: Modifiers::default(),
        }
    }

    fn encode(state: &mut MouseState, mode: TermMode, e: MouseEvent) -> Option<String> {
        state
            .encode(mode, e)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    #[test]
    fn sans_mode_souris_rien_n_est_envoye() {
        let mut state = MouseState::default();
        let press = event(MouseAction::Press(MouseButton::Left), 0, 0);
        assert_eq!(encode(&mut state, TermMode::empty(), press), None);
        let scroll = event(MouseAction::Scroll(1), 0, 0);
        assert_eq!(encode(&mut state, TermMode::empty(), scroll), None);
    }

    #[test]
    fn clic_au_format_sgr() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        let mut state = MouseState::default();
        let mut press = event(MouseAction::Press(MouseButton::Left), 2, 4);
        press.modifiers.ctrl = true;
        assert_eq!(
            encode(&mut state, mode, press).as_deref(),
            Some("\x1b[<16;5;3M")
        );
        let release = event(MouseAction::Release(MouseButton::Left), 2, 4);
        assert_eq!(
            encode(&mut state, mode, release).as_deref(),
            Some("\x1b[<0;5;3m")
        );
        // Mode 1000 : pas de déplacements.
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Move, 3, 4)),
            None
        );
    }

    #[test]
    fn clic_au_format_normal() {
        let mode = TermMode::MOUSE_REPORT_CLICK;
        let mut state = MouseState::default();
        let press = event(MouseAction::Press(MouseButton::Right), 0, 9);
        assert_eq!(
            state.encode(mode, press),
            Some(vec![0x1b, b'[', b'M', 32 + 2, 32 + 10, 32 + 1])
        );
        let release = event(MouseAction::Release(MouseButton::Right), 0, 9);
        assert_eq!(
            state.encode(mode, release),
            Some(vec![0x1b, b'[', b'M', 32 + 3, 32 + 10, 32 + 1])
        );
        // Au-delà de la colonne 223 : impossible à coder.
        let far = event(MouseAction::Press(MouseButton::Left), 0, 230);
        assert_eq!(state.encode(mode, far), None);
    }

    #[test]
    fn positions_en_utf8() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::UTF8_MOUSE;
        let mut state = MouseState::default();
        let press = event(MouseAction::Press(MouseButton::Left), 0, 299);
        let bytes = state.encode(mode, press).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text, format!("\x1b[M {}!", char::from_u32(332).unwrap()));
    }

    #[test]
    fn deplacements_bouton_tenu() {
        let mode = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        let mut state = MouseState::default();
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Move, 1, 1)),
            None
        );
        let press = event(MouseAction::Press(MouseButton::Left), 1, 1);
        encode(&mut state, mode, press);
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Move, 1, 2)).as_deref(),
            Some("\x1b[<32;3;2M")
        );
        // Même cellule : pas de nouveau rapport.
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Move, 1, 2)),
            None
        );
        encode(
            &mut state,
            mode,
            event(MouseAction::Release(MouseButton::Left), 1, 2),
        );
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Move, 1, 3)),
            None
        );
    }

    #[test]
    fn tous_les_deplacements() {
        let mode = TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        let mut state = MouseState::default();
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Move, 0, 0)).as_deref(),
            Some("\x1b[<35;1;1M")
        );
    }

    #[test]
    fn molette() {
        let mode = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        let mut state = MouseState::default();
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Scroll(2), 0, 0)).as_deref(),
            Some("\x1b[<64;1;1M\x1b[<64;1;1M")
        );
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Scroll(-1), 0, 0)).as_deref(),
            Some("\x1b[<65;1;1M")
        );
    }

    #[test]
    fn molette_en_fleches_sur_l_ecran_alternatif() {
        let mode = TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL;
        let mut state = MouseState::default();
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Scroll(2), 0, 0)).as_deref(),
            Some("\x1b[A\x1b[A")
        );
        let mode = mode | TermMode::APP_CURSOR;
        assert_eq!(
            encode(&mut state, mode, event(MouseAction::Scroll(-1), 0, 0)).as_deref(),
            Some("\x1bOB")
        );
        // Écran principal : l'interface fait défiler l'historique.
        let main = TermMode::ALTERNATE_SCROLL;
        assert_eq!(
            encode(&mut state, main, event(MouseAction::Scroll(1), 0, 0)),
            None
        );
    }
}
