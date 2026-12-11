//! Failures when decoding, validating or exchanging a request.

use crate::api::discovery::WORKSPACE_PROTOCOL;
use crate::api::request::RequestError;
use crate::api::validation::CatalogError;
use crate::terminal::TerminalError;
use crate::{ErrorCode, InvalidRejection, Rejection};
use std::{io, result};
use thiserror::Error;

/// Selector failures in a `terminal.resolve` reply. The same codes on
/// other requests have different meanings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalLookupFailure {
    /// No live or retained terminal matched.
    Missing,
    /// More than one terminal matched.
    Ambiguous,
}

impl TerminalLookupFailure {
    /// Encode the selector failure for existing workspace clients.
    #[must_use]
    pub const fn code(self) -> ErrorCode {
        match self {
            Self::Missing => ErrorCode::UnknownTerminal,
            Self::Ambiguous => ErrorCode::InvalidRequest,
        }
    }

    /// Classify a rejection after the host received a terminal selector.
    #[must_use]
    pub const fn from_code(code: ErrorCode) -> Option<Self> {
        match code {
            ErrorCode::UnknownTerminal => Some(Self::Missing),
            ErrorCode::InvalidRequest => Some(Self::Ambiguous),
            _ => None,
        }
    }
}

/// A workspace message failed validation, transmission or host admission.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// The peer advertises a different protocol version.
    #[error(
        "Incompatible workspace protocol. This exchange cannot use protocol {0} with protocol {WORKSPACE_PROTOCOL}"
    )]
    Incompatible(u16),
    /// The server changed after discovery.
    #[error("The host restarted. Check the change.")]
    Restarted,
    /// A field or frame is outside the permitted range.
    #[error("Invalid {0}")]
    Invalid(&'static str),
    /// A command contains too many unescaped bytes.
    #[error("Terminal input exceeds 64 KiB")]
    InputLimit,
    /// A delta cannot follow the previous snapshot.
    #[error("Catalog order changed")]
    Order,
    /// The request does not describe a valid command.
    #[error(transparent)]
    Command(#[from] RequestError),
    /// The server refused a subscription.
    #[error(transparent)]
    Rejected(#[from] Rejection),
    /// The peer sent a malformed rejection.
    #[error(transparent)]
    InvalidRejection(#[from] InvalidRejection),
    /// The host guaranteed that a launch did not commit.
    #[error(transparent)]
    LaunchRejected(Rejection),
    /// A launch reply did not confirm the exact request, target and process.
    #[error("Invalid launch confirmation")]
    Confirmation,
    /// A frame was missing, incomplete or could not be sent.
    #[error("Workspace stream failed")]
    Io(#[from] io::Error),
    /// A record was not valid JSON for its type.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The catalog or a placement violates an ownership or layout rule.
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    /// The terminal cursor or address is invalid.
    #[error(transparent)]
    Terminal(#[from] TerminalError),
}

pub(crate) type Result<T> = result::Result<T, WorkspaceError>;
