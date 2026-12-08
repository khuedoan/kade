//! Workspace identities, block lifetimes and valid layout transitions.

mod block;
mod focus;
mod identity;
pub mod layout;
mod lifecycle;
pub mod names;
pub mod ownership;
mod session;
pub mod terminal;
mod undo;
pub mod validation;
pub mod window;

pub use block::{
    BlockRegistry, CloseGroup, NewTerminal, NotListed, Presence, RegisteredService,
    RegisteredTerminal, StartConflict,
};
pub use focus::WindowFocus;
pub use identity::{
    BlockId, BootId, ClientId, CloseId, ID_INPUT_ERROR, ProcessId, ProcessRef, RegistrationId,
    RequestId, SessionId, TerminalBinding, WindowId,
};
pub use lifecycle::Lifecycle;
pub use session::{MAX_HOSTED_SESSIONS, SessionScope, SessionView};
pub use undo::UndoOrder;

/// Maximum terminal count in one host catalog or saved workspace.
pub const MAX_HOSTED_TERMINALS: usize = 1024;
