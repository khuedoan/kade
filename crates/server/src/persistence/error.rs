use kade_session::BlockId;
use std::path::PathBuf;
use std::{io, result};
use thiserror::Error;

/// Failure to load or persist a workspace.
#[derive(Debug, Error, strum::AsRefStr)]
pub enum Error {
    /// A file or terminal operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A state directory could not be resolved.
    #[error(transparent)]
    Location(#[from] kade_paths::Error),
    /// A workspace database operation failed.
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    /// A pending write prevents an immediate shutdown.
    #[error("A workspace save is in progress")]
    Busy,
    /// A saved record could not be encoded or decoded.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// A saved working directory is not UTF-8.
    #[error("Invalid working directory")]
    Directory,
    /// The deletion journal is unreadable.
    #[error("Cannot read pending restart deletions in {0}")]
    Journal(PathBuf, #[source] serde_json::Error),
    /// The host could not revoke a stored restart command.
    #[error("Cannot remove revoked restart commands for {0}")]
    Delete(BlockId, #[source] rusqlite::Error),
    /// A stored block ID is malformed.
    #[error("Invalid restart block ID: {0}")]
    BlockId(&'static str),
}

impl Error {
    pub(crate) fn log_save_failure(&self, message: &'static str) {
        let sqlite = match self {
            Self::Database(error) => error.sqlite_error(),
            _ => None,
        };
        let io = match self {
            Self::Io(error) => Some(error),
            _ => None,
        };

        tracing::error!(
            reason = self.as_ref(),
            sqlite_code = ?sqlite.map(|error| error.code),
            sqlite_extended_code = ?sqlite.map(|error| error.extended_code),
            io_kind = ?io.map(io::Error::kind),
            os_code = ?io.and_then(io::Error::raw_os_error),
            "{message}"
        );
    }
}

pub(crate) type Result<T> = result::Result<T, Error>;
