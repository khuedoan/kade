//! Conduct one exchange on a workspace stream. Never replay a command after sending it.

mod catalog;
mod compatibility;
mod reply;
mod session;
pub mod target;

use crate::{Error, Result};
pub use catalog::{Catalog, Subscription};
pub use compatibility::open_workspace;
pub(crate) use compatibility::write_compatible;
use kade_protocol::api::block::BlockStream;
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::framing::{MAX_RESPONSE_BYTES, read_probe, write_command, write_probe};
use kade_protocol::api::request::{ApiRequest, BlockRequest, ServerRequest};
use kade_protocol::api::server::ServerInfo;
use kade_protocol::{CloseId, ErrorCode, Rejection, RequestId, SessionId, WindowId, frame};
pub use reply::{SessionCreation, WorkspaceReply};
use serde::Serialize;
use serde::de::DeserializeOwned;
pub(crate) use session::probe_in_epoch;
pub use session::{CommandSession, RequestHost, open_launch};
use std::io::{BufRead, Read, Write};
use std::num::NonZeroU128;
use uuid::Uuid;

pub(crate) fn fresh_id() -> NonZeroU128 {
    NonZeroU128::new(Uuid::new_v4().as_u128()).expect("UUID v4 includes version bits")
}

/// Keep the same key on retries of one launch.
#[must_use]
pub fn request_id() -> RequestId {
    RequestId(fresh_id())
}

/// Switch the connected workspace stream to raw bytes after the provider accepts it.
///
/// # Errors
/// Reject a non-tunnel operation, a denied connection or an incomplete handshake.
pub fn open_tunnel(socket: &mut (impl Read + Write), command: &ApiRequest) -> Result<()> {
    if !matches!(
        command,
        ApiRequest::Block(BlockRequest::Stream {
            request: BlockStream::Accept | BlockStream::Connect,
            ..
        })
    ) {
        return Err(Error::UnexpectedReply);
    }
    write_command(socket, command)?;
    stream_ready(socket)
}

fn stream_ready(reader: &mut dyn Read) -> Result<()> {
    match frame::read_frame(reader)? {
        (b'r', bytes) if bytes.is_empty() => Ok(()),
        (b'e', bytes) => Err(Rejection::decode(&bytes)?.into()),
        _ => Err(Error::UnexpectedReply),
    }
}

/// Read a complete event record. Skip heartbeats and return `None` at a clean end.
///
/// # Errors
/// Reject an incomplete or invalid frame, a host refusal, or a read error.
pub fn read_event(reader: &mut dyn BufRead) -> Result<Option<Vec<u8>>> {
    while !reader.fill_buf()?.is_empty() {
        match frame::read_frame(reader)? {
            (b'h', bytes) if bytes.is_empty() => {}
            (b'm', bytes) => return Ok(Some(frame::read_message(reader, bytes)?)),
            (b'e', bytes) => return Err(Rejection::decode(&bytes)?.into()),
            _ => return Err(Error::UnexpectedReply),
        }
    }
    Ok(None)
}

/// Allocate a permanent session identity.
#[must_use]
pub fn session_id() -> SessionId {
    SessionId(fresh_id())
}

/// Allocate an identity for a new tab.
#[must_use]
pub fn window_id() -> WindowId {
    WindowId(fresh_id())
}

/// Allocate a key to restore one pane or selection.
#[must_use]
pub fn close_id() -> CloseId {
    CloseId(fresh_id())
}

/// A complete command reply for callers that need a single JSON value.
#[derive(Debug, Serialize)]
pub struct Response {
    /// Ordered JSON records.
    pub records: Vec<serde_json::Value>,
    /// Terminal bytes in arrival order, including any non-UTF-8 output.
    pub output: Vec<u8>,
    /// Process exit code, or zero for a reply with no exit status.
    pub code: i32,
}

impl Response {
    /// Decode a command that returns exactly one record.
    ///
    /// # Errors
    /// Reject missing, extra or malformed records.
    pub fn one<T: DeserializeOwned>(self) -> Result<T> {
        let [record] = self.records.try_into().map_err(|_| Error::RecordCount)?;
        Ok(serde_json::from_value(record)?)
    }
}

/// Discover the workspace before sending the first command.
///
/// # Errors
/// Reject a different protocol and missing or malformed metadata.
pub fn probe(reader: &mut dyn Read, writer: &mut dyn Write) -> Result<ServerInfo, WorkspaceError> {
    write_probe(writer)?;
    read_probe(reader)
}

/// A reply to one command. Only the final frame carries an exit code.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// Record tag and payload, after joining any continuation frames.
    Record(u8, Vec<u8>),
    /// An unmodified block of terminal output.
    Output(Vec<u8>),
    /// End of reply and the optional status of the child process.
    Finished(Option<i32>),
    /// The host reached the requested wait deadline.
    TimedOut(Rejection),
}

/// Read one reply, skipping heartbeats and assembling large records.
///
/// # Errors
/// Reject invalid frames and host errors. A wait timeout has a distinct reply.
pub fn read_reply(reader: &mut dyn Read, command: &ApiRequest) -> Result<Reply> {
    loop {
        let (op, data) = frame::read_frame(reader)?;
        return Ok(match (op, data.as_slice()) {
            (b'h', []) => continue,
            (b'm' | b't', _) => Reply::Record(op, frame::read_message(reader, data)?),
            (b'o', _) => Reply::Output(data),
            (b'x', []) => Reply::Finished(None),
            (b'x', [a, b, c, d]) => Reply::Finished(Some(i32::from_be_bytes([*a, *b, *c, *d]))),

            (b'e', message) => {
                let rejection = Rejection::decode(message)?;
                if rejection.code == ErrorCode::WaitTimeout
                    && matches!(command, ApiRequest::Server(ServerRequest::Wait { .. }))
                {
                    Reply::TimedOut(rejection)
                } else {
                    return Err(rejection.into());
                }
            }
            _ => return Err(Error::UnexpectedReply),
        });
    }
}

/// Send a command on a prepared stream. Return the result only after the final frame.
///
/// # Errors
/// Return a transport or command error, a wait timeout, or a failure to decode or bound the
/// reply.
pub fn request(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    command: &ApiRequest,
) -> Result<Response> {
    let operation = command.method();
    let _span = tracing::debug_span!("request", operation).entered();
    tracing::debug!("Sending workspace request");
    write_command(writer, command)?;

    response(reader, command)
}

fn response(reader: &mut dyn Read, command: &ApiRequest) -> Result<Response> {
    let mut response = Response {
        records: Vec::new(),
        output: Vec::new(),
        code: 0,
    };
    let mut remaining = MAX_RESPONSE_BYTES;

    loop {
        match read_reply(reader, command)? {
            Reply::Record(_, record) => {
                let cost = record.len().max(size_of::<serde_json::Value>());
                remaining = remaining.checked_sub(cost).ok_or(Error::ResponseLimit)?;

                response.records.push(serde_json::from_slice(&record)?);
            }
            Reply::Output(bytes) => {
                remaining = remaining
                    .checked_sub(bytes.len())
                    .ok_or(Error::ResponseLimit)?;
                response.output.extend(bytes);
            }
            Reply::Finished(code) => {
                response.code = code.unwrap_or_default();
                tracing::debug!(code = response.code, "Received workspace reply");
                return Ok(response);
            }
            Reply::TimedOut(rejection) => return Err(rejection.into()),
        }
    }
}

#[cfg(test)]
mod tests;
