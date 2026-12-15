use super::address;
use super::service::Refusal;
use super::transfer::DOWNLOAD_SOURCE_FAILED;
use iroh::{RelayUrlParseError, endpoint};
use std::{io, result};
use thiserror::Error;
use tokio::time::error::Elapsed;

#[cfg(test)]
mod tests;

/// A route, stream or file transfer could not be completed.
#[derive(Debug, Error)]
pub enum Error {
    /// The address cannot be used for the requested operation.
    #[error(transparent)]
    Address(#[from] address::Error),
    /// The local device identity could not be loaded.
    #[error(transparent)]
    Identity(#[from] kade_paths::Error),
    /// A local stream, file or runtime failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The peer did not respond within the time limit.
    #[error("Peer operation timed out")]
    Timeout(#[from] Elapsed),
    /// The requested relay URL is invalid.
    #[error("Invalid relay URL")]
    Relay(#[from] RelayUrlParseError),
    /// The endpoint cannot bind to this address.
    #[error("Invalid bind address")]
    Socket(#[from] endpoint::InvalidSocketAddr),
    /// The endpoint failed to start.
    #[error("Cannot bind the Iroh endpoint")]
    Bind(#[from] endpoint::BindError),
    /// The owner has closed this device.
    #[error("Iroh client is closed")]
    Closed,
    /// The peer connection could not be established.
    #[error("Cannot connect to the host")]
    Connect(#[from] endpoint::ConnectError),
    /// The peer connection closed.
    #[error(transparent)]
    Connection(#[from] endpoint::ConnectionError),
    /// The negotiated protocol is unknown.
    #[error("Unknown Kade protocol")]
    Protocol,
    /// No direct or relay route matched the requested type.
    #[error("No matching selected path")]
    Path,
    /// The connection could not supply a pairing code.
    #[error("Cannot derive the pairing code")]
    PairingCode,
    /// The peer did not accept the complete write.
    #[error(transparent)]
    Write(#[from] endpoint::WriteError),
    /// The send stream was closed before the last write.
    #[error(transparent)]
    Finish(#[from] endpoint::ClosedStream),
    /// The peer did not acknowledge the completed stream.
    #[error(transparent)]
    Stopped(#[from] endpoint::StoppedError),
    /// The receive stream failed.
    #[error(transparent)]
    Read(#[from] endpoint::ReadError),
    /// The stream ended before the full record arrived.
    #[error(transparent)]
    Record(#[from] endpoint::ReadExactError),
    /// A bounded record was incomplete or exceeded its limit.
    #[error(transparent)]
    Limit(#[from] endpoint::ReadToEndError),
    /// The peer closed a stream without confirming admission.
    #[error("The host closed the service request")]
    ServiceClosed(#[source] endpoint::ReadExactError),
    /// The service rejected the request before dispatch.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The reverse listener received unexpected control data.
    #[error("Unexpected reverse forward control data")]
    UnexpectedControl,
    /// The size of the source file changed.
    #[error("The selected file changed during transfer")]
    SourceChanged,
    /// The sender sent more data than specified.
    #[error("Transfer exceeds the declared size")]
    TooLong,
    /// The sender ended the stream early.
    #[error("Transfer ended before the declared size")]
    Incomplete,
}

impl Error {
    const fn read_error(&self) -> Option<&endpoint::ReadError> {
        match self {
            Self::Read(error) | Self::Record(endpoint::ReadExactError::ReadError(error)) => {
                Some(error)
            }
            _ => None,
        }
    }

    /// Return whether the sender canceled a partial transfer.
    #[must_use]
    pub const fn canceled(&self) -> bool {
        matches!(
            self.read_error(),
            Some(endpoint::ReadError::Reset(code)) if code.into_inner() != DOWNLOAD_SOURCE_FAILED as u64
        )
    }

    /// A download reset can arrive during a header read, a chunk read or a relay read.
    #[must_use]
    pub fn download_source_failed(&self) -> bool {
        let read = match self {
            Self::Io(error) => error.get_ref().and_then(|cause| cause.downcast_ref()),
            _ => self.read_error(),
        };
        matches!(read, Some(endpoint::ReadError::Reset(code)) if *code == DOWNLOAD_SOURCE_FAILED.into())
    }
}

pub(super) type Result<T, E = Error> = result::Result<T, E>;
