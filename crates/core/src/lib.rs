//! Noyau de CuprIDE, sans interface graphique.
//!
//! - [`Editor`] : état global de l'éditeur (documents ouverts, document actif, workspace).
//!   Chaque document affiché l'est dans un panneau ; le panneau actif décide du document actif
//!   ([`NewPanel`] : où placer un nouveau panneau).
//! - [`brackets`] : parenthèse correspondante, paires fermées automatiquement.
//! - [`diagnostics`] : diagnostics des serveurs de langage, listes d'emplacements.
//! - [`clipboard`] : presse-papiers, fourni par l'application (mémoire par défaut).
//! - [`command`] : registre unique des commandes, utilisé par toutes les sources d'actions.
//! - [`config`] : configuration TOML de l'utilisateur.
//! - [`events`] : événements publiés par le noyau (document ouvert, modifié, enregistré,
//!   fermé, focus changé).
//! - [`lsp`] : serveurs de langage, un par langage et par racine de projet.
//! - [`notifications`] : informations, avertissements et erreurs, avec leur historique.
//! - [`keymap`] : raccourcis clavier, simples ou en séquence, sans aucune logique.
//! - [`Document`] : un texte, son fichier, son historique et ses sélections.
//! - [`session`] : espace de travail enregistré à la fermeture et restauré au lancement.
//! - [`syntax`] : la crate `cupride-syntax` (Tree-sitter), dont le document tient l'arbre.
//!
//! Ne dépend jamais de `render`, `ui` ou `app` : tout le noyau se teste avec `cargo test` et se
//! pilote depuis le REPL console.

pub mod brackets;
pub mod clipboard;
pub mod command;
pub mod completion;
pub mod config;
pub mod debug;
pub mod diagnostics;
pub mod disk;
mod document;
mod editor;
pub mod events;
pub mod git;
pub mod indent;
pub mod keymap;
pub mod language;
pub mod lsp;
pub mod monitors;
pub mod navigation;
pub mod notifications;
mod panels;
pub mod plugins;
pub mod project_search;
pub mod recovery;
pub mod search;
pub mod session;
pub mod snippet;
pub mod tasks;
mod ui_request;
mod windows;

pub use cupride_layout as layout;
pub use cupride_syntax as syntax;
pub use cupride_text as text;
pub use document::{DiskState, Document, DocumentError, LineEnding};
pub use editor::{DocumentId, Editor, TrashFn};
pub use panels::{LayoutMetrics, NewPanel};
pub use ui_request::{PackageAction, PluginAction, TaskRun, TerminalAction, UiRequest};
