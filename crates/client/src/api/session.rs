//! A fresh service stream can carry the command before its first reply.
//! Discovery belongs to one authenticated connection. The workspace can restart
//! independently of the publisher, so the host still checks every request.

use super::{open_workspace, probe};
use crate::{Error, Result};
use kade_protocol::api::catalog::Catalog;
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL, WorkspaceProtocol};
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::framing::{CHECKED_COMMAND, encode_checked, launch};
use kade_protocol::api::request::ApiRequest;
use kade_protocol::api::server::ServerInfo;
use kade_protocol::{BootId, Rejection, frame};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

/// Check the identity of the workspace before writing a queued change.
///
/// # Errors
/// Reject failed discovery and an unknown or changed workspace when an epoch is required.
pub(crate) fn probe_in_epoch(
    reader: &mut dyn Read,
    writer: &mut dyn Write,
    expected: Option<BootId>,
) -> Result<ServerInfo> {
    check_epoch(probe(reader, writer)?, expected)
}

fn check_epoch(info: ServerInfo, expected: Option<BootId>) -> Result<ServerInfo> {
    if expected.is_some_and(|epoch| info.epoch != epoch) {
        return Err(WorkspaceError::Restarted.into());
    }
    Ok(info)
}

/// The host run and protocol that accepted a command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestHost {
    /// The identity of the running host.
    pub epoch: BootId,
    /// The wire format selected before the command was sent.
    pub protocol: WorkspaceProtocol,
}

/// Workspace discovery for one authenticated transport connection.
/// Use a new session after reconnecting. No lock is held while awaiting a reply.
#[derive(Default)]
pub struct CommandSession {
    ready: Mutex<Option<Arc<ServerInfo>>>,
}

impl CommandSession {
    fn discovery(&self) -> Option<Arc<ServerInfo>> {
        self.ready.lock().ok()?.clone()
    }

    fn refresh(&self, previous: Option<&Arc<ServerInfo>>, next: Option<ServerInfo>) {
        let Ok(mut slot) = self.ready.lock() else {
            return;
        };
        let unchanged = match (slot.as_ref(), previous) {
            (None, None) => true,
            (Some(current), Some(old)) => Arc::ptr_eq(current, old),
            _ => false,
        };
        if unchanged {
            *slot = next.map(Arc::new);
        }
    }

    /// Use a complete, validated catalog from this authenticated connection for
    /// first-use discovery. A late catalog must not replace a newer probe.
    pub fn observe_catalog(&self, catalog: &Catalog) {
        if catalog.protocol != WORKSPACE_PROTOCOL {
            return;
        }
        self.refresh(
            None,
            Some(ServerInfo {
                protocol: catalog.protocol,
                epoch: catalog.version.epoch,
                host_name: catalog.host_name.clone(),
                host_build: catalog.host_build.clone(),
            }),
        );
    }

    /// Send one command. Discovery can open a second stream to match an older host.
    /// The opener writes the supplied bytes before waiting for service admission.
    /// Return the reader, writer and server run that accepted this request.
    ///
    /// # Errors
    /// Return the first transport, identity, protocol or admission error. No write
    /// is retried.
    pub fn request<R: Read, W: Write>(
        &self,
        mut open: impl FnMut(&[u8]) -> Result<(R, W)>,
        command: &ApiRequest,
        expected: Option<BootId>,
        policy: ProtocolPolicy,
    ) -> Result<(R, W, RequestHost)> {
        let cached = self.discovery();
        let operation = command.method();
        tracing::debug!(
            operation,
            discovered = cached.is_some(),
            "Opening workspace request"
        );
        if let Some(host) = &cached
            && expected.is_none_or(|epoch| epoch == host.epoch)
            && let Some(first) = encode_checked(host, command)?
        {
            return open(&first)
                .and_then(accepted)
                .map(|(reader, writer)| {
                    (
                        reader,
                        writer,
                        RequestHost {
                            epoch: host.epoch,
                            protocol: WorkspaceProtocol::Current,
                        },
                    )
                })
                .inspect_err(|_| self.refresh(Some(host), None));
        }

        let ((reader, mut writer), version, info) =
            open_workspace(open, policy, Some(command), expected)?;
        let epoch = info.epoch;
        self.refresh(
            cached.as_ref(),
            (version == WorkspaceProtocol::Current).then_some(info),
        );
        super::write_compatible(&mut writer, command, version)?;
        Ok((
            reader,
            writer,
            RequestHost {
                epoch,
                protocol: version,
            },
        ))
    }

    /// Open a combined launch and attachment. A lookup after a lost reply never
    /// becomes a launch.
    ///
    /// # Errors
    /// Reject a changed host or an unconfirmed launch. Any failed attempt discards
    /// its discovery record without replaying the request. An opener that sends
    /// the first frame must mark uncertain writes with [`Error::Unconfirmed`].
    pub fn launch<R: Read, W: Write>(
        &self,
        request: &launch::Request,
        open: impl FnOnce(&[u8]) -> Result<(R, W)>,
    ) -> Result<(launch::Receipt, R, W)> {
        let cached = self.discovery();
        let attempt = || {
            if cached
                .as_ref()
                .is_some_and(|info| info.epoch == request.epoch())
            {
                let (mut reader, writer) = open(&request.encode()?)?;
                let receipt = confirmation(request, &mut reader)?;
                return Ok((receipt, reader, writer));
            }

            let (mut reader, mut writer) = open(&[])?;
            let (info, receipt) = open_launch(request, &mut reader, &mut writer)?;
            self.refresh(cached.as_ref(), Some(info));
            Ok((receipt, reader, writer))
        };
        attempt().inspect_err(|_| self.refresh(cached.as_ref(), None))
    }
}

/// Check the workspace on a new stream before sending a launch or lookup.
///
/// # Errors
/// Reject a changed host, a failed lookup or a refused or unconfirmed launch.
pub fn open_launch(
    request: &launch::Request,
    reader: &mut dyn Read,
    writer: &mut dyn Write,
) -> Result<(ServerInfo, launch::Receipt)> {
    let info = probe_in_epoch(reader, writer, Some(request.epoch()))?;
    let first = request.encode()?;
    writer.write_all(&first).map_err(Error::unconfirmed)?;
    writer.flush().map_err(Error::unconfirmed)?;
    Ok((info, confirmation(request, reader)?))
}

fn confirmation(request: &launch::Request, reader: &mut dyn Read) -> Result<launch::Receipt> {
    match request.receive(reader) {
        Err(WorkspaceError::LaunchRejected(error)) => Err(error.into()),
        result => result.map_err(Error::unconfirmed),
    }
}

fn accepted<R: Read, W>((mut reader, writer): (R, W)) -> Result<(R, W)> {
    let (op, bytes) = frame::read_frame(&mut reader)?;
    match (op, bytes.as_slice()) {
        (CHECKED_COMMAND, []) => Ok((reader, writer)),
        (b'e', _) => Err(Rejection::decode(&bytes)?.into()),
        _ => Err(Error::UnexpectedReply),
    }
}

#[cfg(test)]
mod tests;
