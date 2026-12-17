use crate::pairing::ssh;
use crate::session::structure;
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::validation::CatalogError;
use kade_protocol::shared::InvalidHost;
use kade_protocol::terminal::TerminalError;
use kade_protocol::tunnel::TargetError;
use kade_protocol::{InvalidRejection, Rejection};
use kade_transport::iroh::{self, address};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::str::Utf8Error;
use std::{io, result};
use thiserror::Error;
use tokio::sync::oneshot::error::RecvError;
use tokio::time::error::Elapsed;

/// A client request did not complete.
#[derive(Debug, Error)]
pub enum Error {
    /// The stream failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The workspace request or reply did not pass protocol checks.
    #[error(transparent)]
    Workspace(#[from] WorkspaceError),
    /// A local file lookup failed.
    #[error(transparent)]
    Paths(#[from] kade_paths::Error),
    /// The peer sent an invalid rejection.
    #[error(transparent)]
    InvalidRejection(#[from] InvalidRejection),
    /// The host rejected the operation.
    #[error(transparent)]
    Rejected(#[from] Rejection),
    /// A record could not be decoded.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The reply has a tag or payload that the command does not accept.
    #[error("Unexpected command response")]
    UnexpectedReply,
    /// The complete reply exceeds the client budget.
    #[error("Workspace reply is too large")]
    ResponseLimit,
    /// The server could not save the workspace for an update.
    #[error("Cannot save the workspace for restart. Wait for pending edits and try again")]
    UpdateSave,
    /// The process was replaced or could not shut down after confirmation.
    #[error("The local server changed after the update check")]
    UpdateChanged,
    /// The workspace rejected an edit before sending it.
    #[error(transparent)]
    Layout(#[from] structure::Rejection),
    /// A terminal binding or record is invalid.
    #[error(transparent)]
    Terminal(#[from] TerminalError),
    /// A catalog entry violates a workspace rule.
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    /// The peer failed the initial protocol check.
    #[error("Cannot verify the workspace protocol")]
    Discovery(#[source] WorkspaceError),
    /// The legacy host cannot accept this operation under the current contract.
    #[error("{method} requires workspace protocol {required}. The host uses {host}")]
    CommandProtocol {
        /// Workspace operation name.
        method: &'static str,
        /// Protocol reported by the host.
        host: u16,
        /// Protocol required for this operation.
        required: u16,
    },
    /// A single-record reply was empty or had extra records.
    #[error("Expected one workspace record")]
    RecordCount,
    /// The reply identifies a different host run.
    #[error("The host returned a receipt from a different server run")]
    ReceiptRun,
    /// The acknowledged resource differs from the requested resource.
    #[error("The host confirmed a different {0}")]
    ReceiptTarget(&'static str),
    /// An edit receipt predates a confirmed revision.
    #[error("The host returned an inconsistent workspace revision.")]
    ReceiptRevision,
    /// Another mutation displaced the restored selection before attachment.
    #[error("The restored window changed. Pending input discarded.")]
    RestoreSuperseded,
    /// The process at the selected split point was replaced.
    #[error("Split anchor is no longer connected")]
    SplitAnchor,
    /// A launch write may have reached the server. Only a lookup is safe.
    #[error("The host may have started the pane")]
    Unconfirmed(#[source] Box<Self>),
    /// The host did not confirm the launch or its subsequent lookup.
    #[error("Could not confirm the pane launch ({launch})")]
    Lookup {
        /// The initial connection or receipt error.
        launch: Box<Self>,
        /// The failure of the lookup on a fresh stream.
        #[source]
        lookup: Box<Self>,
    },
    /// The caller dropped a pending operation.
    #[error("{0} canceled")]
    Canceled(&'static str),
    /// Opening the local workspace socket failed.
    #[error("Connecting to {0}")]
    Socket(PathBuf, #[source] io::Error),
    /// The workspace path cannot identify a host.
    #[error("Host path is not Unicode")]
    HostPath,
    /// An authenticated transport operation failed.
    #[error(transparent)]
    Transport(#[from] iroh::Error),
    /// The local device helper could not start.
    #[error("Cannot start the local Kade service")]
    LocalPeer(#[source] io::Error),
    /// A local grant command ran but did not succeed.
    #[error("Cannot {0}. Check the local Kade service.")]
    DeviceCommand(&'static str, ExitStatus),
    /// SSH could not authorize the local device.
    #[error(transparent)]
    Ssh(#[from] ssh::Error),
    /// A host address or invitation could not be encoded.
    #[error(transparent)]
    Address(#[from] address::Error),
    /// The supplied address cannot be used for a connection.
    #[error("Check the host public key or pairing invitation.")]
    InvalidAddress(#[source] address::Error),
    /// A shared host record has invalid identity or metadata.
    #[error(transparent)]
    Host(#[from] InvalidHost),
    /// A local host record contains invalid text.
    #[error("A saved host record is not UTF-8")]
    SavedText(#[from] Utf8Error),
    /// The device has no home host.
    #[error("Choose a home host first")]
    NoHome,
    /// Another host replaced the selected home before the edit completed.
    #[error("The home host changed during sync")]
    HomeChanged,
    /// The shared directory message exceeds its limit.
    #[error("Shared message is too large")]
    SharedLimit,
    /// The peer refused a shared directory request.
    #[error("{0}")]
    Shared(String),
    /// An operation reached its deadline.
    #[error("{0}")]
    Timeout(&'static str, #[source] Elapsed),
    /// This host revoked the current device grant.
    #[error("Access denied. Pair this device again.")]
    Denied,
    /// The peer refused the invitation.
    #[error("Pairing invitation is invalid, expired, or used")]
    Invitation,
    /// The host did not confirm the device.
    #[error("Pairing rejected, canceled, or expired")]
    Pairing,
    /// The forwarding target is invalid.
    #[error(transparent)]
    ForwardTarget(#[from] TargetError),
    /// The forwarding worker exited before reporting a result.
    #[error("Kade forward stopped unexpectedly")]
    ForwardStopped(#[from] RecvError),
    /// A reverse forward requires an existing local socket.
    #[error("Use an absolute path to a local Unix socket")]
    SocketTarget,
    /// TCP listener acknowledgment contained an invalid port.
    #[error("Invalid bound TCP port")]
    ForwardPort,
    /// The host listener cannot bind because the address is already occupied.
    #[error("The host forward address is in use")]
    ForwardAddressInUse,
    /// The pinned forwarding connection has closed.
    #[error("The host disconnected from the forward")]
    ForwardDisconnected,
    /// The peer ended the control stream.
    #[error("The host closed the reverse forward")]
    ReverseClosed,
    /// The request does not identify this reverse forward.
    #[error("Unexpected reverse forward stream")]
    ReverseRequest,
    /// A new connection cannot reuse the identity of an old one.
    #[error("Terminal connection counter exhausted")]
    GenerationLimit,
}

/// Result of a host operation or client state transition.
pub type Result<T, E = Error> = result::Result<T, E>;

impl Error {
    /// A closed or interrupted transport can leave the process running.
    #[must_use]
    pub fn disconnected(&self) -> bool {
        match self {
            Self::Io(error) | Self::Socket(_, error) | Self::Transport(iroh::Error::Io(error)) => {
                matches!(
                    error.kind(),
                    ErrorKind::UnexpectedEof
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionRefused
                        | ErrorKind::BrokenPipe
                        | ErrorKind::NotConnected
                        | ErrorKind::TimedOut
                )
            }
            Self::Timeout(..)
            | Self::Transport(iroh::Error::Connection(_) | iroh::Error::Timeout(_)) => true,
            _ => false,
        }
    }

    pub(crate) fn unconfirmed(error: impl Into<Self>) -> Self {
        Self::Unconfirmed(Box::new(error.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, ErrorKind};

    #[test]
    fn disconnected_only_after_transport_loss() {
        for (kind, expected) in [
            (ErrorKind::UnexpectedEof, true),
            (ErrorKind::ConnectionReset, true),
            (ErrorKind::TimedOut, true),
            (ErrorKind::PermissionDenied, false),
            (ErrorKind::InvalidData, false),
        ] {
            assert_eq!(Error::Io(kind.into()).disconnected(), expected);
        }
        assert!(!Error::Denied.disconnected());
        assert!(!Error::Canceled("Connection").disconnected());
    }
}
