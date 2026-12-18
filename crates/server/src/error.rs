use crate::blocks::terminal;
use crate::{ClientError, persistence};
use kade_protocol::ErrorCode;
use kade_protocol::api::error::{TerminalLookupFailure, WorkspaceError};
use kade_protocol::api::validation::CatalogError;
use kade_protocol::api::window::WindowError;
use kade_protocol::terminal::TerminalError;
use kade_session::layout::LayoutError;
use kade_session::layout::floating::FloatingError;
use kade_session::names::LookupError;
use kade_session::{BlockId, StartConflict};
use std::num::{NonZeroU16, TryFromIntError};
use std::path::PathBuf;
use std::sync::Arc;
use std::{io, result};

/// Failure to start, restore or change a workspace.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The socket, shell or file operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A request or response could not be encoded.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The workspace lock was unavailable.
    #[error("Cannot lock the Kade workspace. Check for another running host")]
    Lock(#[source] io::Error),
    /// Opening the workspace store failed.
    #[error("Cannot open the saved workspace")]
    Open(#[source] persistence::Error),
    /// A persistent operation failed.
    #[error(transparent)]
    Store(#[from] persistence::Error),
    /// The saved workspace is malformed.
    #[error("Cannot read the saved workspace")]
    Decode(#[source] serde_json::Error),
    /// The saved workspace uses a different format.
    #[error("Unsupported workspace version {0}")]
    Version(u32),
    /// The server could not restore the saved state at startup.
    #[error(
        "Cannot restore the workspace. Correct the error and restart the host. Set KADE_RESUME=0 for a temporary workspace."
    )]
    Restore(#[source] Box<Self>),
    /// The server could not restart a particular shell.
    #[error("Cannot restore {name:?} ({pane})")]
    RestoreShell {
        /// Tab title or terminal name.
        name: String,
        /// Shell to restore.
        pane: String,
        /// Failure during acquisition.
        #[source]
        source: Box<Self>,
    },
    /// The host could not bind a saved listener at its assigned port.
    #[error(
        "Cannot use listener {block} on 127.0.0.1:{port}. {source}. Correct the error and restart the host."
    )]
    ListenerUnavailable {
        /// The saved block ID.
        block: BlockId,
        /// The port to bind.
        port: NonZeroU16,
        /// Failure during acquisition.
        #[source]
        source: Arc<io::Error>,
    },
    /// The saved workspace violates an ownership or size constraint.
    #[error("{0}")]
    Saved(&'static str),
    /// A local directory could not be resolved.
    #[error(transparent)]
    Paths(#[from] kade_paths::Error),
    /// The host configuration failed validation.
    #[error(transparent)]
    Config(#[from] kade_config::Error),
    /// The workspace socket path has no name.
    #[error("Missing socket name")]
    Socket,
    /// The socket path has no parent.
    #[error("Missing workspace directory")]
    Directory,
    /// Shutdown has started.
    #[error("Workspace is stopping")]
    Stopping,
    /// A request ended with a specific wire failure.
    #[error(transparent)]
    Code(#[from] ErrorCode),
    /// A human selector did not identify a unique terminal.
    #[error(transparent)]
    BlockSelector(#[from] LookupError<BlockId>),
    /// The workspace message failed validation or transmission.
    #[error(transparent)]
    Protocol(#[from] WorkspaceError),
    /// The terminal address or request is invalid.
    #[error(transparent)]
    Attachment(#[from] TerminalError),
    /// The terminal worker refused the operation.
    #[error(transparent)]
    Worker(#[from] terminal::Error),
    /// A command on the connected desktop failed.
    #[error(transparent)]
    Desktop(#[from] ClientError),
    /// The selection or insertion point is invalid.
    #[error(transparent)]
    Tab(#[from] WindowError),
    /// The catalog violates a workspace invariant.
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    /// A resource index exceeds the wire limit.
    #[error(transparent)]
    Index(#[from] TryFromIntError),
    /// A field is invalid.
    #[error("Invalid {0}")]
    Invalid(&'static str),
    /// The named resource does not exist.
    #[error("Unknown {0}")]
    Missing(&'static str),
    /// The Undo entry expired.
    #[error("This {0} can no longer be restored")]
    Expired(&'static str),
    /// The process at the old address has closed.
    #[error("The original terminal closed")]
    Replaced,
    /// A request reused a retained ID with different arguments.
    #[error("Request ID was used with different arguments")]
    RequestConflict,
    /// A different close used this operation ID.
    #[error("Close operation ID is already in use")]
    CloseConflict,
    /// The client already requested this launch.
    #[error("This launch already completed. Resolve it to attach as a viewer")]
    AlreadyLaunched,
    /// The host has no available slot for this resource.
    #[error("{0} limit reached")]
    Limit(&'static str),
    /// The tab cannot hold another split.
    #[error("Tab layout is full")]
    LayoutLimit,
    /// An Undo entry holds the tab ID.
    #[error("Tab ID is reserved for Undo")]
    TabReserved,
    /// The placement or source has changed since selection.
    #[error("{0}")]
    Stale(&'static str),
    /// The requested change conflicts with existing workspace state.
    #[error("{0}")]
    Conflict(&'static str),
    /// The request does not meet the operation requirements.
    #[error("{0}")]
    Unsupported(&'static str),
    /// The destination session is closed.
    #[error("Restore session {0:?} first")]
    RestoreSession(String),
    /// The host controls this environment variable.
    #[error("Reserved environment variable {0}")]
    Environment(String),
    /// The requested working directory is unavailable.
    #[error("Cannot use working directory {}: {}", .0.display(), .1)]
    WorkingDirectory(PathBuf, #[source] io::Error),
    /// The process has no accessible working directory.
    #[error("The terminal directory is unavailable")]
    NoWorkingDirectory,
    /// The event consumer fell behind.
    #[error("Workspace event queue overflow")]
    EventsFull,
    /// The host stopped before a wait completed.
    #[error("Host stopped while waiting for completion")]
    WaitInterrupted,
    /// The launch conflicts with an existing terminal.
    #[error(transparent)]
    Start(#[from] StartConflict),
    /// The layout cannot accept this edit.
    #[error(transparent)]
    Layout(#[from] LayoutError),
    /// The floating pane cannot be placed.
    #[error(transparent)]
    Floating(#[from] FloatingError),
}

pub(super) type Result<T> = result::Result<T, Error>;

impl Error {
    pub(super) const fn code(&self) -> ErrorCode {
        match self {
            Self::Code(code) => *code,
            Self::BlockSelector(error) => match error {
                LookupError::Unknown(_) => TerminalLookupFailure::Missing.code(),
                LookupError::Ambiguous(..) => TerminalLookupFailure::Ambiguous.code(),
            },
            Self::Worker(error) => error.code(),
            Self::Replaced | Self::Attachment(TerminalError::Replaced) => ErrorCode::Replaced,
            Self::Protocol(WorkspaceError::Restarted) => ErrorCode::Restarted,
            Self::Protocol(WorkspaceError::Command(error)) => error.code(),
            Self::Protocol(
                WorkspaceError::Invalid(_)
                | WorkspaceError::InputLimit
                | WorkspaceError::Incompatible(_),
            )
            | Self::Invalid(_)
            | Self::Index(_)
            | Self::Unsupported(_)
            | Self::Environment(_)
            | Self::Attachment(_)
            | Self::RequestConflict
            | Self::CloseConflict => ErrorCode::InvalidRequest,
            _ => ErrorCode::Rejected,
        }
    }
}
