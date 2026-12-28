//! Terminal intégré de CuprIDE.
//!
//! - [`Shell`] : le programme lancé dans le terminal, par défaut le shell de l'utilisateur
//!   (`$SHELL`, ou celui de la base des utilisateurs, en shell de connexion sous Unix ;
//!   `%ComSpec%` sous Windows), ou celui de la configuration.
//! - [`Pty`] : pseudo-terminal créé avec `portable-pty` (ConPTY sous Windows), son processus,
//!   et sa taille transmise au processus. Lecture, écriture et attente de la fin se font dans
//!   des threads ; la sortie arrive en [`Event`], et l'application est réveillée par un
//!   [`Waker`].
//!
//! Le thread principal n'attend jamais le processus : il écrit sans bloquer et relève la sortie
//! ([`Pty::events`]) quand il est réveillé.

mod pty;
mod shell;

pub use pty::{Error, Event, ExitStatus, Pty, Size, Waker};
pub use shell::Shell;
