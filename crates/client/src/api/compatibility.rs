//! Match the host's workspace protocol before a CLI command can use it.

use crate::{Error, Result};
use kade_protocol::api::block::PaneTarget;
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL, WorkspaceProtocol};
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::framing::{read_host_probe, write_command, write_host_probe};
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, FilesystemRequest, ServerRequest, SessionRequest, TerminalRequest,
    WindowRequest,
};
use kade_protocol::api::server::ServerInfo;
use kade_protocol::api::window::{PanePercent, SplitAnchor};
use kade_protocol::{BootId, frame};
use std::io::{Read, Write};

/// Open a stream with an admitted protocol and host identity.
/// The opener sends its probe on the selected socket or authenticated route.
///
/// # Errors
/// Reject an unsupported protocol, malformed discovery, changed host, or
/// command outside the host's compatibility contract. Never send the command.
pub fn open_workspace<R: Read, W: Write>(
    mut open: impl FnMut(&[u8]) -> Result<(R, W)>,
    policy: ProtocolPolicy,
    command: Option<&ApiRequest>,
    expected: Option<BootId>,
) -> Result<((R, W), WorkspaceProtocol, ServerInfo)> {
    let mut discover = |requested| {
        let mut first = [0; frame::HEADER_LEN + size_of::<u16>()];
        write_host_probe(&mut first.as_mut_slice(), requested)?;
        let mut link = open(&first)?;
        let (version, info) = read_host_probe(&mut link.0, policy).map_err(Error::Discovery)?;
        Ok::<_, Error>((link, version, info))
    };
    let (link, version, info) = discover(WorkspaceProtocol::Current)?;
    if expected.is_some_and(|epoch| epoch != info.epoch) {
        return Err(WorkspaceError::Restarted.into());
    }
    if version == WorkspaceProtocol::Current {
        return Ok((link, version, info));
    }

    let needs_current = matches!(
        command,
        Some(
            ApiRequest::Window(WindowRequest::Files { .. })
                | ApiRequest::Filesystem(FilesystemRequest::Watch)
        )
    );
    if let Some(command) = command
        && !legacy_command(command)
        && (version != WorkspaceProtocol::V27 || needs_current)
    {
        return Err(Error::CommandProtocol {
            method: command.method(),
            host: version.number(),
            required: if needs_current {
                WORKSPACE_PROTOCOL
            } else {
                27
            },
        });
    }

    drop(link);
    let (link, confirmed, current) = discover(version)?;
    if confirmed != version || current.epoch != info.epoch {
        return Err(WorkspaceError::Restarted.into());
    }
    Ok((link, version, current))
}

pub(crate) fn write_compatible(
    writer: &mut dyn Write,
    command: &ApiRequest,
    version: WorkspaceProtocol,
) -> Result<()> {
    if matches!(version, WorkspaceProtocol::V23 | WorkspaceProtocol::V26)
        && let ApiRequest::Window(WindowRequest::Launch {
            request_id,
            target: PaneTarget::Split(split),
            cwd,
            argv,
            options,
        }) = command
        && split.percent.is_none()
    {
        let mut split = split.clone();
        split.percent = Some(PanePercent::HALF);
        let legacy = ApiRequest::Window(WindowRequest::Launch {
            request_id: *request_id,
            target: PaneTarget::Split(split),
            cwd: cwd.clone(),
            argv: argv.clone(),
            options: options.clone(),
        });
        return Ok(write_command(writer, &legacy)?);
    }
    Ok(write_command(writer, command)?)
}

const fn legacy_command(command: &ApiRequest) -> bool {
    match command {
        ApiRequest::Window(WindowRequest::Launch {
            target: PaneTarget::Split(split),
            ..
        }) => {
            matches!(split.anchor, SplitAnchor::Pane(_))
                && match split.percent {
                    Some(share) => matches!(share.get(), 10..=49 | 51..=90),
                    None => true,
                }
        }
        ApiRequest::Server(
            ServerRequest::Info
            | ServerRequest::Logs
            | ServerRequest::Status
            | ServerRequest::Wait { .. },
        )
        | ApiRequest::Session(
            SessionRequest::Inspect { .. }
            | SessionRequest::List {
                include_closed: false,
            }
            | SessionRequest::Rename { .. }
            | SessionRequest::Delete { .. }
            | SessionRequest::Move { .. },
        )
        | ApiRequest::Window(
            WindowRequest::Inspect { .. }
            | WindowRequest::Launch { .. }
            | WindowRequest::Focus { .. }
            | WindowRequest::Rename { .. }
            | WindowRequest::Move { .. }
            | WindowRequest::Transfer { .. }
            | WindowRequest::Resize { .. }
            | WindowRequest::Layer { .. }
            | WindowRequest::Arrange { .. },
        )
        | ApiRequest::Block(
            BlockRequest::List { .. }
            | BlockRequest::Inspect { .. }
            | BlockRequest::Event { .. }
            | BlockRequest::Rename { .. }
            | BlockRequest::Focus { .. }
            | BlockRequest::Zoom { .. },
        )
        | ApiRequest::Terminal(
            TerminalRequest::List
            | TerminalRequest::Resolve { .. }
            | TerminalRequest::Capture { .. }
            | TerminalRequest::Run { .. },
        ) => true,
        ApiRequest::Session(SessionRequest::Create {
            initial_windows, ..
        }) => initial_windows.is_empty(),
        _ => false,
    }
}
