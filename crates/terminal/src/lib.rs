//! Terminal intégré de CuprIDE.
//!
//! - [`Shell`] : le programme lancé dans le terminal, par défaut le shell de l'utilisateur
//!   (`$SHELL`, ou celui de la base des utilisateurs, en shell de connexion sous Unix ;
//!   `%ComSpec%` sous Windows), ou celui de la configuration.
//! - [`Pty`] : pseudo-terminal créé avec `portable-pty` (ConPTY sous Windows), son processus,
//!   et sa taille transmise au processus. Lecture, écriture et attente de la fin se font dans
//!   des threads ; la sortie arrive en [`Event`], et l'application est réveillée par un
//!   [`Waker`].
//! - [`Emulator`] : la sortie interprétée par `alacritty_terminal` (séquences d'échappement,
//!   16, 256 et 16 millions de couleurs, écran alternatif, historique, mises à jour
//!   synchronisées) dans une grille de [`Cell`] aux couleurs résolues par la [`Palette`] du
//!   thème ; rapports de souris aux formats normal, UTF-8 et SGR ; lignes modifiées
//!   ([`Damage`]) pour ne redessiner qu'elles.
//!
//! La sortie de [`Pty::events`] est donnée à [`Emulator::advance`], et ses
//! [`Effect::Reply`] (position du curseur, couleurs demandées…) sont écrites au processus avec
//! [`Pty::write`] : certains programmes, et ConPTY sous Windows, attendent ces réponses.
//!
//! Le thread principal n'attend jamais le processus : il écrit sans bloquer et relève la sortie
//! ([`Pty::events`]) quand il est réveillé.

mod color;
mod emulator;
mod keys;
mod links;
mod mouse;
mod pty;
mod session;
mod shell;

pub use color::{Palette, Rgb};
pub use emulator::{
    Cell, Cursor, CursorShape, DEFAULT_SCROLLBACK, Damage, Effect, Emulator, FindError, LineDamage,
    SelectionKind, Underline,
};
pub use keys::{KeyModifiers, TermKey, encode_key, encode_paste, encode_text};
pub use links::{Link, find_links, link_at};
pub use mouse::{Modifiers, MouseAction, MouseButton, MouseEvent, MouseMode};
pub use pty::{Error, Event, ExitStatus, Pty, Size, Waker};
pub use session::{Session, Update};
pub use shell::Shell;
