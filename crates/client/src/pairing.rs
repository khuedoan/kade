//! Owner-confirmed pairing uses its own ALPN so neither side can fall back to
//! the automatic invitation protocol.

pub mod ssh;
use crate::{Error, Result};
use kade_protocol::pairing::{ACCEPTED, CHALLENGE, DENIED, LIFETIME, PENDING};
use kade_transport::iroh::service::Protocol;
use kade_transport::iroh::{Device, OPEN_TIMEOUT, Route, address};
use std::sync::Arc;
use tokio::time;

/// Compare the code on both devices. Return the host address after approval.
///
/// # Errors
/// Fails on an invalid invitation, a connection error, a timeout or an owner decision to deny
/// access.
pub fn pair(invitation: &str, show_code: impl FnOnce(&str)) -> Result<String> {
    let (target, token) = address::confirmation(invitation)?;
    let route = Route::new(Arc::new(Device::local()?), target);

    route.device().runtime().block_on(async {
        let (connection, mut send, mut recv) = time::timeout(OPEN_TIMEOUT, async {
            let connection = route
                .connect(&[], Protocol::Pair(address::InvitationMode::Confirm))
                .await?;
            let (mut send, mut recv) = connection.open_stream().await?;
            send.write_all(&token).await?;

            let mut status = [0];
            recv.read_exact(&mut status).await?;
            if status[0] != PENDING {
                return Err(Error::Invitation);
            }

            Ok::<_, Error>((connection, send, recv))
        })
        .await
        .map_err(|source| Error::Timeout("Timed out requesting pairing", source))??;

        show_code(&connection.comparison_code(&token)?);
        let mut status = [DENIED];
        time::timeout(LIFETIME, recv.read_exact(&mut status))
            .await
            .map_err(|source| Error::Timeout("Pairing expired", source))??;
        if status[0] != CHALLENGE {
            return Err(Error::Pairing);
        }

        time::timeout(OPEN_TIMEOUT, async {
            let mut nonce = [0; 32];
            recv.read_exact(&mut nonce).await?;
            send.write_all(&nonce).await?;
            send.finish()?;
            recv.read_exact(&mut status).await?;
            Ok::<_, Error>(())
        })
        .await
        .map_err(|source| Error::Timeout("Timed out confirming pairing", source))??;
        if status[0] != ACCEPTED {
            return Err(Error::Pairing);
        }

        Ok(address::ticket(route.address())?)
    })
}
