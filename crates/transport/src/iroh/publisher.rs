//! Read the public identity of a publisher attached to a local workspace.

use super::EndpointId;
use crate::local;
use std::io::{self, Read as _};
use std::path::Path;
use std::time::Duration;

/// The publisher returns its public ID and closes this socket without reading a request.
pub const ID_SOCKET: &str = "pub-id.sock";

/// Read an already running publisher's public ID.
///
/// # Errors
/// Rejects an unavailable publisher, a nonprivate workspace, or an invalid reply.
pub fn read_id(workspace: &Path) -> io::Result<EndpointId> {
    kade_paths::check_private_directory(workspace)?;
    let stream = local::connect(workspace.join(ID_SOCKET))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    let mut bytes = Vec::new();
    stream.take(33).read_to_end(&mut bytes)?;
    let bytes = bytes
        .try_into()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    EndpointId::from_bytes(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
