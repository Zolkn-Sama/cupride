//! Analyse syntaxique de CuprIDE, avec [Tree-sitter](https://tree-sitter.github.io).
//!
//! - [`languages`] : langages pris en charge, leur grammaire et leurs requêtes. Les grammaires
//!   Rust, C et Markdown sont intégrées, en attendant les paquets de langage.
//! - [`Syntax`] : arbre syntaxique d'un document, tenu à jour à chaque modification : seule la
//!   zone modifiée est réanalysée, et une analyse longue passe dans un thread.
//! - [`Highlight`] : catégories de coloration d'une plage ([`Syntax::highlights`]), langages
//!   imbriqués compris (blocs de code dans du Markdown).
//! - Structure du code : nœud parent ou enfant d'une sélection ([`Syntax::expand`],
//!   [`Syntax::shrink`]), fonctions ([`Syntax::functions`]), zones repliables
//!   ([`Syntax::fold_regions`]), symboles pour le plan du document ([`Syntax::symbols`]).
//!
//! Cette crate ne dépend que de `cupride-text` : elle ignore tout des documents, des vues et du
//! thème.

mod edits;
mod folds;
mod highlight;
pub mod languages;
mod source;
mod structure;
mod symbols;
mod syntax;

pub use edits::{MAX_INCREMENTAL_EDITS, input_edits};
pub use folds::FoldRegion;
pub use highlight::{Highlight, MAX_HIGHLIGHT_BYTES};
pub use languages::{LanguageConfig, WasmGrammar, config_for, register_wasm, supported};
pub use structure::partner;
pub use symbols::Symbol;
pub use syntax::{SYNC_BUDGET, Syntax, Waker};
pub use tree_sitter::{Node, Tree};
