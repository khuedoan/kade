//! Verify invitations and register a device only after its live reply.

use super::access::{Access, InvitationMode, Verification};
use super::{Error, PairingEvent, Result};
use kade_protocol::pairing;
use kade_transport::iroh::{Connection, RecvStream, SendStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::{task, time};

async fn confirm_pairing(
    conn: &Connection,
    token: &[u8; 32],
    access: Arc<Mutex<Access>>,
    send: &mut SendStream,
    recv: &mut RecvStream,
) -> Result<u8> {
    let peer = conn.peer();
    let code = conn.comparison_code(token)?;
    let (decision, events) = {
        let mut access = access.lock().expect("device access mutex");
        (access.request(peer, token, &code), access.events.clone())
    };
    let Some(mut decision) = decision else {
        return Ok(pairing::DENIED);
    };

    time::timeout(Duration::from_secs(10), send.write_all(&[pairing::PENDING])).await??;
    if let Some(events) = &events {
        drop(events.try_send(PairingEvent::Pending(code.clone(), peer)));
    }
    tokio::select! {
        result = decision.changed() => if result.is_err() {
            return Ok(pairing::DENIED);
        },
        _ = send.acknowledged() => return Ok(pairing::DENIED),
    }

    let response = async {
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce)?;
        send.write_all(&[pairing::CHALLENGE]).await?;
        send.write_all(&nonce).await?;

        let mut reply = [0; 32];
        recv.read_exact(&mut reply).await?;
        recv.expect_end().await?;
        Ok::<_, Error>(reply == nonce)
    };
    let verification = tokio::select! {
        biased;
        _ = decision.changed() => Verification::Unconfirmed,
        result = time::timeout(Duration::from_secs(5), response) => match result {
            Ok(Ok(true)) => Verification::Confirmed,
            Ok(Ok(false) | Err(_)) | Err(_) => Verification::Unconfirmed,
        },
    };

    let saved = task::spawn_blocking(move || {
        access
            .lock()
            .expect("device access mutex")
            .finish_confirmation(peer, &code, verification)
    })
    .await?;

    let (status, event) = match saved {
        Ok(true) => (pairing::ACCEPTED, PairingEvent::Paired(peer)),
        Ok(false) => (pairing::DENIED, PairingEvent::Denied(peer)),
        Err(error) => (pairing::DENIED, PairingEvent::Failed(error)),
    };
    if let Some(events) = events {
        drop(events.try_send(event));
    }
    Ok(status)
}

pub(super) async fn pair(
    conn: &Connection,
    mode: InvitationMode,
    access: Arc<Mutex<Access>>,
) -> Result<bool> {
    let limit = Duration::from_secs(10);
    let (mut send, mut recv, token) = time::timeout(limit, async {
        let (send, mut recv) = conn.accept_stream().await?;
        let mut token = [0; 32];
        recv.read_exact(&mut token).await?;
        if mode == InvitationMode::Automatic {
            recv.expect_end().await?;
        }

        Ok::<_, Error>((send, recv, token))
    })
    .await??;

    let peer = conn.peer();
    let status = if mode == InvitationMode::Confirm {
        confirm_pairing(conn, &token, access, &mut send, &mut recv).await?
    } else {
        let result = task::spawn_blocking(move || {
            access
                .lock()
                .expect("device access mutex")
                .redeem(peer, &token)
        })
        .await?;

        match result {
            Ok(true) => pairing::ACCEPTED,
            Ok(false) => pairing::DENIED,
            Err(error) => {
                tracing::error!(reason = error.as_ref(), "Cannot save paired device");
                2
            }
        }
    };

    time::timeout(limit, send.write_all(&[status])).await??;
    send.finish()?;
    if !time::timeout(limit, send.acknowledged()).await?? {
        return Err(Error::NoReceipt);
    }

    Ok(status == pairing::ACCEPTED)
}
