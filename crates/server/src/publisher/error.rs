use kade_protocol::shared::InvalidHost;
use kade_transport::iroh::{self, address};
use std::{io, result};
use tokio::sync::watch::error::SendError;
use tokio::task::JoinError;
use tokio::time::error::Elapsed;

/// A publisher could not open a workspace, authorize a device or serve a request.
#[derive(Debug, thiserror::Error, strum::AsRefStr)]
pub enum Error {
    /// A socket, file or signal operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The publisher has no private identity path.
    #[error(transparent)]
    Location(#[from] kade_paths::Error),
    /// The public address or device invitation is invalid.
    #[error(transparent)]
    Address(#[from] address::Error),
    /// An authenticated stream or endpoint failed.
    #[error(transparent)]
    Transport(#[from] iroh::Error),
    /// A device exceeded the deadline.
    #[error("Publisher request timed out")]
    Timeout(#[from] Elapsed),
    /// A publisher worker did not complete.
    #[error("Publisher worker stopped")]
    Task(#[from] JoinError),
    /// A stored record or a shared message is invalid.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The system did not supply random bytes.
    #[error("Cannot generate a pairing token")]
    Random(#[from] getrandom::Error),
    /// The workspace publisher lock could not be acquired.
    #[error("Workspace publisher already active or lock unavailable")]
    Lock(#[source] io::Error),
    /// No device has access and the publisher has no invitation.
    #[error("Allow a client device ID or start with --pair-confirm or --pair-qr")]
    NoAccess,
    /// The workspace has no listener.
    #[error("Missing tty.sock. Start the workspace with `kade host` first")]
    MissingSocket,
    /// The publisher does not track paired devices.
    #[error("Pairing disabled")]
    NoPairing,
    /// No live device has this confirmation code.
    #[error("No pending request with that code")]
    NoRequest,
    /// The device left before the owner answered.
    #[error("Client disconnected")]
    Disconnected(#[from] SendError<()>),
    /// There is no invitation to cancel.
    #[error("No open invitation")]
    NoInvitation,
    /// The saved device list could not be opened.
    #[error("Cannot open the paired device list")]
    Devices(#[source] io::Error),
    /// The invitation does not belong to this publisher.
    #[error("Invalid publisher invitation")]
    Invitation,
    /// The publisher does not own the local identity.
    #[error("Unexpected publisher identity")]
    WrongPublisher,
    /// The publisher has no route.
    #[error("Publisher has no route yet. Try again.")]
    Offline,
    /// The publisher could not save a new grant.
    #[error("Cannot save the SSH device grant.")]
    Grant,
    /// The device access lock was poisoned.
    #[error("Device access unavailable")]
    Unavailable,
    /// The client did not acknowledge the pairing result.
    #[error("The device stopped receiving the pairing result")]
    NoReceipt,
    /// The requested reverse port is unavailable.
    #[error("Cannot bind the allowed reverse port")]
    ReversePort(#[source] io::Error),
    /// Another service holds the reverse socket lock.
    #[error("Cannot lock the reverse socket")]
    ReverseSocket(#[source] io::Error),
    /// The final host count exceeds the limit.
    #[error("Shared host list is full")]
    HostsLimit,
    /// A directory entry has an invalid key, address or label.
    #[error(transparent)]
    InvalidHost(#[from] InvalidHost),
    /// The private host list is unreadable or too large.
    #[error("Cannot read the shared host list")]
    Hosts(#[source] io::Error),
}

pub(super) type Result<T> = result::Result<T, Error>;
