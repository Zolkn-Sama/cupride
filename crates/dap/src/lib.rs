//! Client DAP (Debug Adapter Protocol) de CuprIDE : dialogue avec les adaptateurs de débogage
//! (lldb-dap, debugpy, delve…), pour déboguer n'importe quel langage.

mod connection;
pub mod fake;
pub mod protocol;
mod session;

pub use connection::{Connection, Event, Waker, free_port};
pub use protocol::Message;
pub use session::{
    BreakpointStatus, Frame, Scope, Session, SessionEvent, SourceBreakpoint, StartKind,
    StartOptions, State, Stop, Thread, Variable,
};
