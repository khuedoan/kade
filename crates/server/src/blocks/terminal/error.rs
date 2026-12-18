use kade_protocol::ErrorCode;
use kade_protocol::terminal::TerminalError;
use std::{io, result};

/// A terminal operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The PTY or its stream failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The request or process identity is invalid.
    #[error(transparent)]
    Protocol(#[from] TerminalError),
    /// The host refused this operation.
    #[error(transparent)]
    Code(#[from] ErrorCode),
    /// The terminal could not encode input.
    #[error(transparent)]
    Terminal(#[from] kade_terminal::Error),
    /// The terminal could not export its screen.
    #[error(transparent)]
    Export(#[from] kade_terminal::ExportError),
    /// The worker can no longer handle commands.
    #[error("Terminal ended")]
    Ended,
    /// A full queue prevented input.
    #[error("Terminal input queue is full")]
    QueueFull,
    /// The shell has no keyboard state.
    #[error("Terminal keyboard modes are unavailable")]
    Keyboard,
    /// The shell has no terminal screen.
    #[error("Terminal screen is unavailable")]
    Screen,
    /// The worker is hidden during the Undo period.
    #[error("Terminal is closed")]
    Closed,
    /// The terminal cannot accept another viewer.
    #[error("Terminal attachment limit reached")]
    AttachmentLimit,
    /// The requested range or format requires a live shell.
    #[error("Finished jobs keep only the text screen")]
    FinishedFormat,
    /// The job has no final screen.
    #[error("Final terminal screen was not retained")]
    NotRetained,
}

pub(crate) type Result<T> = result::Result<T, Error>;

impl Error {
    pub(crate) const fn code(&self) -> ErrorCode {
        match self {
            Self::Code(code) => *code,
            Self::Protocol(TerminalError::Replaced) => ErrorCode::Replaced,
            Self::Protocol(_) => ErrorCode::InvalidRequest,
            _ => ErrorCode::Rejected,
        }
    }
}
