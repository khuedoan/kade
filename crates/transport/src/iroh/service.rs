//! Negotiate a service before passing its stream to a caller.

use super::address::InvitationMode;
use super::{Connection, Error, RecvStream, Result, SendStream, relay};
use crate::policy::Feature;
use iroh::endpoint::{ReadError, ReadExactError, WriteError};

/// The operation selected by the authenticated handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// Check the existing device grant.
    Workspace,
    /// Redeem an invitation using its required approval method.
    Pair(InvitationMode),
    /// Look up a route in the operator's account directory.
    AccountDirectory,
}

impl Protocol {
    pub(super) const PUBLISHER: [Self; 3] = [
        Self::Workspace,
        Self::Pair(InvitationMode::Automatic),
        Self::Pair(InvitationMode::Confirm),
    ];

    pub(super) const fn feature(self) -> Feature {
        match self {
            Self::Workspace | Self::AccountDirectory => Feature::RemoteAccess,
            Self::Pair(_) => Feature::Pairing,
        }
    }

    /// The Iroh application protocol for this operation.
    #[must_use]
    pub const fn alpn(self) -> &'static [u8] {
        match self {
            Self::Workspace => b"kade/panes/1",
            Self::Pair(InvitationMode::Automatic) => b"kade/pair-connect/1",
            Self::Pair(InvitationMode::Confirm) => b"kade/pair/2",
            Self::AccountDirectory => b"kade/account-directory/1",
        }
    }

    pub(super) fn negotiated(name: &[u8]) -> Option<Self> {
        Self::PUBLISHER
            .into_iter()
            .chain([Self::AccountDirectory])
            .find(|p| p.alpn() == name)
    }
}

/// Open a service on a new bidirectional stream.
///
/// # Errors
/// Fails on a transport error or if the host refuses the request.
pub async fn open_service(
    connection: &Connection,
    request: &[u8],
) -> Result<(SendStream, RecvStream)> {
    request_service(connection.open_stream().await?, request)
        .await?
        .into_stream()
}

/// A service that did not forward the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// The host has no free stream slots.
    #[error("The host has reached its stream limit")]
    Busy,
    /// The selected service is unavailable.
    #[error("Host could not open the requested service")]
    Unavailable,
}

/// Only a refusal proves that the publisher did not forward a command.
pub enum Admission {
    /// The host opened the service.
    Granted(SendStream, RecvStream),
    /// The host rejected the stream before dispatch.
    Refused(Refusal),
}

impl Admission {
    /// Extract the streams after admission.
    ///
    /// # Errors
    /// Returns the host refusal reason.
    pub fn into_stream(self) -> Result<(SendStream, RecvStream)> {
        match self {
            Self::Granted(tx, rx) => Ok((tx, rx)),
            Self::Refused(reason) => Err(reason.into()),
        }
    }
}

/// Send a service request after the stream opens.
///
/// # Errors
/// A transport failure can leave the outcome unknown.
pub async fn request_service(
    (mut tx, mut rx): (SendStream, RecvStream),
    request: &[u8],
) -> Result<Admission> {
    match tx.0.write_all(request).await {
        Err(WriteError::Stopped(code)) if code == relay::AT_CAPACITY.into() => {
            return Ok(Admission::Refused(Refusal::Busy));
        }
        result => result?,
    }

    let mut status = [0];
    match rx.0.read_exact(&mut status).await {
        Err(ReadExactError::ReadError(ReadError::Reset(code)))
            if code == relay::AT_CAPACITY.into() =>
        {
            return Ok(Admission::Refused(Refusal::Busy));
        }
        result => result.map_err(Error::ServiceClosed)?,
    }
    if status[0] == 0 {
        Ok(Admission::Granted(tx, rx))
    } else {
        Ok(Admission::Refused(Refusal::Unavailable))
    }
}

#[cfg(test)]
mod tests {
    use super::{InvitationMode, Protocol};

    #[test]
    fn only_the_selected_operation_can_run_on_a_connection() {
        for protocol in Protocol::PUBLISHER
            .into_iter()
            .chain([Protocol::AccountDirectory])
        {
            assert_eq!(Protocol::negotiated(protocol.alpn()), Some(protocol));
        }
        assert_eq!(
            Protocol::negotiated(b"kade/pair/2"),
            Some(Protocol::Pair(InvitationMode::Confirm))
        );
        assert!(Protocol::negotiated(b"").is_none());
    }
}
