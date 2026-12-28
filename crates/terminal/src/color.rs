//! Couleurs du terminal : les 16 couleurs ANSI de la palette, le cube 6×6×6 et les gris des 256
//! couleurs, les couleurs 24 bits, et celles redéfinies par les programmes (OSC 4, 10, 11, 12).

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb as AnsiRgb};

/// Couleur 24 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    /// Rouge.
    pub r: u8,
    /// Vert.
    pub g: u8,
    /// Bleu.
    pub b: u8,
}

impl Rgb {
    /// Couleur `r`, `g`, `b`.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Couleur `0xRRGGBB`.
    pub const fn hex(value: u32) -> Self {
        Self::new((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    /// Couleur atténuée (texte `dim`) : deux tiers de sa luminosité.
    fn dim(self) -> Self {
        let scale = |c: u8| (u16::from(c) * 2 / 3) as u8;
        Self::new(scale(self.r), scale(self.g), scale(self.b))
    }
}

impl From<AnsiRgb> for Rgb {
    fn from(rgb: AnsiRgb) -> Self {
        Self::new(rgb.r, rgb.g, rgb.b)
    }
}

impl From<Rgb> for AnsiRgb {
    fn from(rgb: Rgb) -> Self {
        Self {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        }
    }
}

/// Couleurs de base du terminal, fournies par le thème.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    /// Texte.
    pub foreground: Rgb,
    /// Fond.
    pub background: Rgb,
    /// Curseur ; `None` : couleur du texte sous le curseur, inversée.
    pub cursor: Option<Rgb>,
    /// Les 16 couleurs ANSI : noir, rouge, vert, jaune, bleu, magenta, cyan, blanc, puis leurs
    /// versions vives.
    pub ansi: [Rgb; 16],
}

impl Default for Palette {
    /// Couleurs d'xterm.
    fn default() -> Self {
        Self {
            foreground: Rgb::hex(0xe5e5e5),
            background: Rgb::hex(0x000000),
            cursor: None,
            ansi: [
                Rgb::hex(0x000000),
                Rgb::hex(0xcd0000),
                Rgb::hex(0x00cd00),
                Rgb::hex(0xcdcd00),
                Rgb::hex(0x0000ee),
                Rgb::hex(0xcd00cd),
                Rgb::hex(0x00cdcd),
                Rgb::hex(0xe5e5e5),
                Rgb::hex(0x7f7f7f),
                Rgb::hex(0xff0000),
                Rgb::hex(0x00ff00),
                Rgb::hex(0xffff00),
                Rgb::hex(0x5c5cff),
                Rgb::hex(0xff00ff),
                Rgb::hex(0x00ffff),
                Rgb::hex(0xffffff),
            ],
        }
    }
}

/// Niveaux du cube 6×6×6 des 256 couleurs.
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

impl Palette {
    /// Couleur d'indice `index` dans la table des couleurs du terminal (0 à 255 : les 256
    /// couleurs ; puis texte, fond, curseur, couleurs atténuées…), redéfinie par le programme
    /// ou celle de la palette.
    pub(crate) fn indexed(&self, overrides: &Colors, index: usize) -> Rgb {
        if let Some(rgb) = overrides[index] {
            return rgb.into();
        }
        match index {
            0..=15 => self.ansi[index],
            16..=231 => {
                let i = index - 16;
                Rgb::new(
                    CUBE_LEVELS[i / 36],
                    CUBE_LEVELS[(i / 6) % 6],
                    CUBE_LEVELS[i % 6],
                )
            }
            232..=255 => {
                let level = 8 + 10 * (index - 232) as u8;
                Rgb::new(level, level, level)
            }
            _ => self.named(overrides, index),
        }
    }

    /// Couleurs nommées au-delà des 256 : texte, fond, curseur, versions atténuées et vive.
    fn named(&self, overrides: &Colors, index: usize) -> Rgb {
        const FOREGROUND: usize = NamedColor::Foreground as usize;
        const BACKGROUND: usize = NamedColor::Background as usize;
        const CURSOR: usize = NamedColor::Cursor as usize;
        const DIM_BLACK: usize = NamedColor::DimBlack as usize;
        const DIM_WHITE: usize = NamedColor::DimWhite as usize;
        const BRIGHT_FOREGROUND: usize = NamedColor::BrightForeground as usize;
        const DIM_FOREGROUND: usize = NamedColor::DimForeground as usize;
        match index {
            FOREGROUND | BRIGHT_FOREGROUND => self.foreground,
            BACKGROUND => self.background,
            CURSOR => self.cursor.unwrap_or(self.foreground),
            DIM_BLACK..=DIM_WHITE => self.indexed(overrides, index - DIM_BLACK).dim(),
            DIM_FOREGROUND => self.indexed(overrides, FOREGROUND).dim(),
            _ => self.foreground,
        }
    }

    /// Couleur d'une cellule.
    pub(crate) fn resolve(&self, overrides: &Colors, color: Color) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb.into(),
            Color::Indexed(index) => self.indexed(overrides, usize::from(index)),
            Color::Named(name) => self.indexed(overrides, name as usize),
        }
    }

    /// Couleur du curseur, si le thème ou le programme (OSC 12) en donne une.
    pub(crate) fn cursor(&self, overrides: &Colors) -> Option<Rgb> {
        overrides[NamedColor::Cursor].map(Rgb::from).or(self.cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_256_couleurs() {
        let palette = Palette::default();
        let none = Colors::default();
        assert_eq!(palette.indexed(&none, 1), palette.ansi[1]);
        assert_eq!(palette.indexed(&none, 16), Rgb::new(0, 0, 0));
        assert_eq!(palette.indexed(&none, 196), Rgb::new(255, 0, 0));
        assert_eq!(palette.indexed(&none, 110), Rgb::new(135, 175, 215));
        assert_eq!(palette.indexed(&none, 231), Rgb::new(255, 255, 255));
        assert_eq!(palette.indexed(&none, 232), Rgb::new(8, 8, 8));
        assert_eq!(palette.indexed(&none, 255), Rgb::new(238, 238, 238));
    }

    #[test]
    fn couleurs_nommees_et_redefinies() {
        let palette = Palette::default();
        let mut overrides = Colors::default();
        assert_eq!(
            palette.resolve(&overrides, Color::Named(NamedColor::Background)),
            palette.background
        );
        assert_eq!(
            palette.resolve(&overrides, Color::Named(NamedColor::DimRed)),
            Rgb::new(136, 0, 0)
        );
        assert_eq!(
            palette.resolve(&overrides, Color::Spec(AnsiRgb { r: 1, g: 2, b: 3 })),
            Rgb::new(1, 2, 3)
        );
        assert_eq!(palette.cursor(&overrides), None);
        overrides[NamedColor::Cursor] = Some(AnsiRgb { r: 9, g: 9, b: 9 });
        overrides[4] = Some(AnsiRgb { r: 1, g: 1, b: 1 });
        assert_eq!(palette.cursor(&overrides), Some(Rgb::new(9, 9, 9)));
        assert_eq!(palette.indexed(&overrides, 4), Rgb::new(1, 1, 1));
    }
}
