use crate::{InvalidRejection, Rejection};
use std::str::Utf8Error;
use thiserror::Error;

/// An invalid terminal message or an out-of-order change of state.
#[derive(Debug, Error)]
pub enum TerminalError {
    /// The address did not contain three nonzero IDs.
    #[error("Invalid terminal address")]
    Address,
    /// The attachment operation did not match the address format.
    #[error("Invalid addressed attachment")]
    Attachment,
    /// The identity no longer describes the running shell.
    #[error("Terminal process changed")]
    Replaced,
    /// The terminal stream opened without a complete cursor.
    #[error("Missing terminal attachment boundary")]
    MissingBoundary,
    /// An attachment can establish a cursor only once per connection.
    #[error("Duplicate terminal attachment boundary")]
    DuplicateBoundary,
    /// The cursor has an invalid length.
    #[error("Invalid terminal position")]
    Position,
    /// The resume request lacks a mode, cursor or name.
    #[error("Invalid terminal resume request")]
    Resume,
    /// The resume name is not UTF-8.
    #[error("Invalid terminal name")]
    Name(#[from] Utf8Error),
    /// The reply does not match the last confirmed cursor.
    #[error("Terminal resume position changed")]
    Changed,
    /// The next cursor would wrap around.
    #[error("Terminal replay sequence exhausted")]
    Exhausted,
    /// A live record interrupted the initial snapshot.
    #[error("Live terminal record before the first screen")]
    Incomplete,
    /// A snapshot record exceeded its byte budget.
    #[error("Terminal snapshot record is too large")]
    RecordLimit,
    /// The host sent invalid geometry.
    #[error("Invalid terminal dimensions")]
    Dimensions,
    /// The host sent an unrecognized control state.
    #[error("Invalid pane control state")]
    Control,
    /// The foreground program report could not be decoded.
    #[error("Invalid terminal program report")]
    Program(#[from] serde_json::Error),
    /// The host rejected the attachment.
    #[error(transparent)]
    Rejected(#[from] Rejection),
    /// The peer sent a malformed rejection.
    #[error(transparent)]
    InvalidRejection(#[from] InvalidRejection),
    /// The frame is not valid in the current state.
    #[error("Invalid terminal frame")]
    Frame,
}
