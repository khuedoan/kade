//! Workspace identities, block lifetimes and valid layout transitions.

mod identity;
mod lifecycle;
pub mod names;
pub mod ownership;
mod session;
pub mod terminal;

pub use identity::{
    BlockId, BootId, ClientId, CloseId, ID_INPUT_ERROR, ProcessId, ProcessRef, RegistrationId,
    RequestId, SessionId, TerminalBinding, WindowId,
};
pub use lifecycle::Lifecycle;
pub use session::{MAX_HOSTED_SESSIONS, SessionScope, SessionView};

/// Maximum terminal count in one host catalog or saved workspace.
pub const MAX_HOSTED_TERMINALS: usize = 1024;
