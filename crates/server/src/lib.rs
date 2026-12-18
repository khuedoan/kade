//! Run a shared workspace and its persistent terminal processes.

mod admission;
mod platform;
pub mod programs;
pub mod publisher;
mod shell;
pub mod terminfo;

/// What to create when no workspace was saved.
#[derive(Clone, Copy)]
pub enum StartMode {
    /// One terminal without a session.
    Bare,
    /// One terminal in a new session.
    Session,
    /// A named session with local update control for the desktop that starts it.
    Desktop,
}
