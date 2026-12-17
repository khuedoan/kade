//! Use the local CLI to manage grants. A remote workspace cannot perform these operations.

use crate::connection::PeerId;
use crate::{Error, Result};
use kade_protocol::pairing;
use kade_transport::iroh::address;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

/// A single-use code that grants access to the local workspace.
pub struct Invitation {
    /// Share this text only with the intended device.
    pub text: String,
    /// Local deadline for displaying or copying the code.
    pub expires: Instant,
}

fn peer(cli: &Path, args: &[&str], operation: &'static str) -> Result<Vec<u8>> {
    let reply = Command::new(cli)
        .arg("peer")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(Error::LocalPeer)?;
    if !reply.status.success() {
        return Err(Error::DeviceCommand(operation, reply.status));
    }
    Ok(reply.stdout)
}

/// Replace any outstanding invitation for this computer.
///
/// # Errors
/// Fails if the local publisher cannot issue a valid automatic invitation.
pub fn invite(cli: &Path) -> Result<Invitation> {
    let expires = Instant::now() + pairing::LIFETIME;
    let bytes = peer(cli, &["invite"], "share this machine")?;
    let text = address::read_ticket(bytes.as_slice())?;
    if !address::is_invitation(&text) {
        return Err(Error::UnexpectedReply);
    }
    Ok(Invitation { text, expires })
}

/// List public keys that can connect to this computer.
///
/// # Errors
/// Fails if the local grant list cannot be read or contains an invalid key.
pub fn list(cli: &Path) -> Result<Vec<PeerId>> {
    let bytes = peer(cli, &["devices"], "list paired devices")?;
    str::from_utf8(&bytes)
        .map_err(|_| Error::UnexpectedReply)?
        .lines()
        .map(str::parse)
        .collect()
}

/// Remove a grant and disconnect the device.
///
/// # Errors
/// Fails if the local service cannot revoke the grant.
pub fn revoke(cli: &Path, id: &PeerId) -> Result<()> {
    peer(cli, &["revoke", id.as_str()], "revoke device access")?;
    Ok(())
}
