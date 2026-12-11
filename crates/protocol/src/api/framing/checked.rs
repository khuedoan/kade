//! A fresh service stream can carry the command before its first reply.
//! Discovery belongs to one authenticated connection. The workspace can restart
//! independently of the publisher, so the host still checks every request.

use crate::api::discovery::{WORKSPACE_PROTOCOL, decode};
use crate::api::error::{Result, WorkspaceError};
use crate::api::request::{ApiRequest, RequestError};
use crate::api::server::ServerInfo;
use crate::frame::{self, FRAME_LIMIT};
use kade_session::BootId;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::io::Write;

/// An ordinary command and its required host run.
pub const CHECKED_COMMAND: u8 = b'!';

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checked<C> {
    protocol: u16,
    epoch: BootId,
    command: C,
}

/// Validate the current workspace before acknowledging and dispatching the command.
/// The acknowledgement accepts only the envelope. The normal reply gives the result.
///
/// # Errors
/// Reject a different protocol, a changed host, a malformed request or a failed write.
pub fn accept_checked(writer: &mut dyn Write, data: &[u8], epoch: BootId) -> Result<ApiRequest> {
    let request: Checked<ApiRequest> = decode(data).map_err(|error| match error {
        WorkspaceError::Json(_) => serde_json::from_slice::<Checked<&RawValue>>(data)
            .map_or_else(
                |_| RequestError::checked_envelope(),
                |request| RequestError::describe_json(request.command.get().as_bytes()),
            )
            .into(),
        error => error,
    })?;
    if request.epoch != epoch {
        return Err(WorkspaceError::Restarted);
    }
    super::validate(&request.command)?;
    frame::write_frame(writer, CHECKED_COMMAND, &[])?;
    Ok(request.command)
}

/// Bind a command to one host run. Return `None` if it needs the streaming path.
///
/// # Errors
/// Return a serialization error.
pub fn encode_checked(host: &ServerInfo, command: &ApiRequest) -> Result<Option<Vec<u8>>> {
    super::validate(command)?;
    let data = serde_json::to_vec(&Checked {
        protocol: WORKSPACE_PROTOCOL,
        epoch: host.epoch,
        command,
    })?;
    if data.len() > FRAME_LIMIT {
        return Ok(None);
    }

    let mut frame = Vec::with_capacity(frame::HEADER_LEN + data.len());
    frame::write_frame(&mut frame, CHECKED_COMMAND, &data)?;
    Ok(Some(frame))
}
