//! Messages on a workspace stream. `kade-client` conducts the exchange.

mod checked;
pub mod launch;

pub use checked::{CHECKED_COMMAND, accept_checked, encode_checked};

use crate::api::block::BlockEvent;
use crate::api::discovery::{ProtocolPolicy, WorkspaceProtocol, decode_with};
use crate::api::error::{Result, WorkspaceError};
use crate::api::request::{ApiRequest, BlockRequest};
use crate::api::server::ServerInfo;
use crate::frame;
use std::io::{self, Read, Write};

/// Version query sent before the first command on a workspace stream.
pub const PROBE: u8 = b'?';

/// Ask for the workspace protocol and identity.
///
/// # Errors
/// Return any write error.
pub fn write_probe(writer: &mut dyn Write) -> io::Result<()> {
    write_host_probe(writer, WorkspaceProtocol::Current)
}

/// Send the requested workspace protocol in the discovery frame.
///
/// # Errors
/// Return any write error.
pub fn write_host_probe(writer: &mut dyn Write, protocol: WorkspaceProtocol) -> io::Result<()> {
    frame::write_frame(writer, PROBE, &protocol.number().to_be_bytes())
}

/// Decode the workspace identity.
///
/// # Errors
/// Reject a different protocol and missing or malformed metadata.
pub fn read_probe(reader: &mut dyn Read) -> Result<ServerInfo> {
    Ok(read_host_probe(reader, ProtocolPolicy::Exact)?.1)
}

/// Read the host identity and admit its protocol for this exchange.
///
/// # Errors
/// Reject an unsupported protocol or missing or malformed metadata.
pub fn read_host_probe(
    reader: &mut dyn Read,
    policy: ProtocolPolicy,
) -> Result<(WorkspaceProtocol, ServerInfo)> {
    let (kind, data) = frame::read_frame(reader)?;
    if kind != PROBE {
        return Err(WorkspaceError::Invalid("workspace protocol reply"));
    }
    decode_with(&data, policy)
}

/// Maximum UTF-8 input size before JSON escaping.
pub const MAX_SEND_BYTES: usize = 64 * 1024;

const fn validate(command: &ApiRequest) -> Result<()> {
    if let ApiRequest::Block(BlockRequest::Event {
        event: BlockEvent::Text(text),
        ..
    }) = command
        && text.len() > MAX_SEND_BYTES
    {
        return Err(WorkspaceError::InputLimit);
    }
    Ok(())
}

/// Write one complete JSON command.
///
/// # Errors
/// Reject invalid lengths before writing and propagate encoding and I/O errors.
pub fn write_command(writer: &mut dyn Write, command: &ApiRequest) -> Result<()> {
    validate(command)?;
    let json = serde_json::to_vec(command)?;
    Ok(frame::write_message(writer, COMMAND, &json)?)
}

/// Assemble and validate the entire command before dispatch.
///
/// # Errors
/// Reject incomplete frames, invalid JSON and oversized commands.
pub fn read_command(reader: &mut dyn Read, first: Vec<u8>) -> Result<ApiRequest> {
    let json = frame::read_message(reader, first)?;
    let command = ApiRequest::from_json(&json)?;
    validate(&command)?;
    Ok(command)
}

/// Maximum size of a live capture or a buffered workspace reply.
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[cfg(test)]
mod tests;

/// Local publisher header. The payload identifies the authenticated peer and its grants.
pub const PUBLISHED_PEER: u8 = 0xfe;

/// Subscribe to the workspace or activity catalog.
pub const CATALOG_SUBSCRIBE: u8 = b'C';
/// Request the initial workspace and ordered changes on this stream.
pub const WORKSPACE_CATALOG: &[u8] = b"workspace";
/// Request the highest priority activity report for each live pane, in tab order.
pub const ACTIVITY_CATALOG: &[u8] = b"activity";

/// Frame tag for JSON workspace requests and forwarded desktop actions.
pub const COMMAND: u8 = b'P';
