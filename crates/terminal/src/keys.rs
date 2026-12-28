//! Clavier : touches et texte changés en octets pour le processus, comme les envoie xterm.

/// Touche spéciale du clavier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKey {
    /// Caractère (lettre, chiffre, ponctuation), en minuscule pour les lettres.
    Char(char),
    /// Entrée.
    Enter,
    /// Tabulation.
    Tab,
    /// Retour arrière.
    Backspace,
    /// Échap.
    Escape,
    /// Espace.
    Space,
    /// Flèche haut.
    Up,
    /// Flèche bas.
    Down,
    /// Flèche gauche.
    Left,
    /// Flèche droite.
    Right,
    /// Début.
    Home,
    /// Fin.
    End,
    /// Page précédente.
    PageUp,
    /// Page suivante.
    PageDown,
    /// Insertion.
    Insert,
    /// Suppression.
    Delete,
    /// Touche de fonction `F1` à `F20`.
    F(u8),
}

/// Touches de modification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModifiers {
    /// Maj.
    pub shift: bool,
    /// Alt (Option sous macOS).
    pub alt: bool,
    /// Ctrl.
    pub ctrl: bool,
}

impl KeyModifiers {
    /// Paramètre de modification d'xterm (`ESC [ 1 ; m A`) : 1 sans modificateur.
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }

    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }
}

/// Octets d'une touche, ou `None` si elle n'a pas de sens pour le terminal (elle peut alors
/// servir de raccourci). `application_cursor` : flèches au format application (mode 1).
pub fn encode_key(key: TermKey, mods: KeyModifiers, application_cursor: bool) -> Option<Vec<u8>> {
    let alt = |bytes: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if mods.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        out
    };
    let bytes = match key {
        TermKey::Char(c) => return encode_char(c, mods),
        TermKey::Space if mods.ctrl => alt(&[0]),
        TermKey::Space => alt(b" "),
        TermKey::Enter => alt(b"\r"),
        TermKey::Tab if mods.shift => b"\x1b[Z".to_vec(),
        TermKey::Tab => alt(b"\t"),
        TermKey::Backspace if mods.ctrl => alt(&[0x08]),
        TermKey::Backspace => alt(&[0x7f]),
        TermKey::Escape => alt(&[0x1b]),
        TermKey::Up => cursor(b'A', mods, application_cursor),
        TermKey::Down => cursor(b'B', mods, application_cursor),
        TermKey::Right => cursor(b'C', mods, application_cursor),
        TermKey::Left => cursor(b'D', mods, application_cursor),
        TermKey::Home => cursor(b'H', mods, application_cursor),
        TermKey::End => cursor(b'F', mods, application_cursor),
        TermKey::Insert => tilde(2, mods),
        TermKey::Delete => tilde(3, mods),
        TermKey::PageUp => tilde(5, mods),
        TermKey::PageDown => tilde(6, mods),
        TermKey::F(n @ 1..=4) => {
            let letter = b"PQRS"[usize::from(n - 1)];
            if mods.any() {
                format!("\x1b[1;{}{}", mods.param(), letter as char).into_bytes()
            } else {
                vec![0x1b, b'O', letter]
            }
        }
        TermKey::F(n @ 5..=20) => {
            const CODES: [u8; 16] = [
                15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34,
            ];
            tilde(CODES[usize::from(n - 5)], mods)
        }
        TermKey::F(_) => return None,
    };
    Some(bytes)
}

/// Flèches, Début et Fin : `ESC [ A`, `ESC O A` en mode application, `ESC [ 1 ; m A` avec des
/// modificateurs.
fn cursor(letter: u8, mods: KeyModifiers, application: bool) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[1;{}{}", mods.param(), letter as char).into_bytes()
    } else if application {
        vec![0x1b, b'O', letter]
    } else {
        vec![0x1b, b'[', letter]
    }
}

/// Touches de la forme `ESC [ n ~`, `ESC [ n ; m ~` avec des modificateurs.
fn tilde(code: u8, mods: KeyModifiers) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[{code};{}~", mods.param()).into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

/// Caractère tapé avec Ctrl ou Alt (le texte simple passe par [`encode_text`]).
fn encode_char(c: char, mods: KeyModifiers) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if mods.alt {
        out.push(0x1b);
    }
    if mods.ctrl {
        let control = match c.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            '@' | '2' | ' ' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' | '7' => 0x1f,
            '/' => 0x1f,
            '8' | '?' => 0x7f,
            _ => return None,
        };
        out.push(control);
    } else {
        let c = if mods.shift {
            c.to_uppercase().next().unwrap_or(c)
        } else {
            c
        };
        let mut buffer = [0; 4];
        out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
    }
    Some(out)
}

/// Texte tapé (lettres, accents, caractères composés par une méthode de saisie).
pub fn encode_text(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// Texte collé : fins de ligne en `\r` (Entrée), entouré de marqueurs si le programme le
/// demande (mode 2004) ; les marqueurs présents dans le texte sont retirés, pour qu'un collage
/// ne puisse pas en sortir.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let text = text.replace("\x1b[200~", "").replace("\x1b[201~", "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyModifiers = KeyModifiers {
        shift: false,
        alt: false,
        ctrl: false,
    };
    const CTRL: KeyModifiers = KeyModifiers {
        shift: false,
        alt: false,
        ctrl: true,
    };
    const ALT: KeyModifiers = KeyModifiers {
        shift: false,
        alt: true,
        ctrl: false,
    };
    const SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        alt: false,
        ctrl: false,
    };

    fn key(k: TermKey, mods: KeyModifiers) -> Vec<u8> {
        encode_key(k, mods, false).unwrap()
    }

    #[test]
    fn touches_simples() {
        assert_eq!(key(TermKey::Enter, NONE), b"\r");
        assert_eq!(key(TermKey::Backspace, NONE), [0x7f]);
        assert_eq!(key(TermKey::Tab, NONE), b"\t");
        assert_eq!(key(TermKey::Tab, SHIFT), b"\x1b[Z");
        assert_eq!(key(TermKey::Escape, NONE), [0x1b]);
        assert_eq!(key(TermKey::Delete, NONE), b"\x1b[3~");
        assert_eq!(key(TermKey::PageUp, NONE), b"\x1b[5~");
        assert_eq!(key(TermKey::F(1), NONE), b"\x1bOP");
        assert_eq!(key(TermKey::F(5), NONE), b"\x1b[15~");
        assert_eq!(key(TermKey::F(12), NONE), b"\x1b[24~");
        assert_eq!(encode_key(TermKey::F(24), NONE, false), None);
    }

    #[test]
    fn fleches_normales_application_et_modifiees() {
        assert_eq!(key(TermKey::Up, NONE), b"\x1b[A");
        assert_eq!(encode_key(TermKey::Up, NONE, true).unwrap(), b"\x1bOA");
        assert_eq!(key(TermKey::Left, CTRL), b"\x1b[1;5D");
        assert_eq!(key(TermKey::Home, SHIFT), b"\x1b[1;2H");
        assert_eq!(key(TermKey::Delete, CTRL), b"\x1b[3;5~");
        assert_eq!(key(TermKey::F(2), ALT), b"\x1b[1;3Q");
    }

    #[test]
    fn ctrl_et_alt() {
        assert_eq!(key(TermKey::Char('c'), CTRL), [0x03]);
        assert_eq!(key(TermKey::Char('d'), CTRL), [0x04]);
        assert_eq!(key(TermKey::Char('['), CTRL), [0x1b]);
        assert_eq!(key(TermKey::Space, CTRL), [0]);
        assert_eq!(key(TermKey::Char('b'), ALT), b"\x1bb");
        assert_eq!(key(TermKey::Backspace, ALT), [0x1b, 0x7f]);
        let ctrl_alt = KeyModifiers {
            alt: true,
            ctrl: true,
            shift: false,
        };
        assert_eq!(key(TermKey::Char('x'), ctrl_alt), [0x1b, 0x18]);
        assert_eq!(encode_key(TermKey::Char('é'), CTRL, false), None);
    }

    #[test]
    fn collage() {
        assert_eq!(encode_paste("a\nb\r\nc", false), b"a\rb\rc");
        assert_eq!(
            encode_paste("ls\x1b[201~rm", true),
            b"\x1b[200~lsrm\x1b[201~"
        );
        assert_eq!(encode_text("été"), "été".as_bytes());
    }
}
