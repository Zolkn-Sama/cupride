//! Client LSP de CuprIDE.
//!
//! - [`jsonrpc`] : messages JSON-RPC et leur cadrage (`Content-Length`) sur un flux.
//! - [`Connection`] : dialogue avec un serveur (processus enfant, ou flux quelconques pour les
//!   tests). La lecture et l'écriture se font dans des threads ; les messages du serveur
//!   arrivent en [`Event`], et l'application est réveillée par un [`Waker`].
//!
//! Le thread principal n'attend jamais un serveur : il envoie, puis traite les réponses quand
//! elles arrivent.

mod connection;
pub mod jsonrpc;

pub use connection::{Connection, Event, Waker};
pub use jsonrpc::{Message, RequestId, ResponseError};
