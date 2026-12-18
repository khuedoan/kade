//! Dispatch workspace operations. A finite reply ends with exactly one completion frame.

use crate::admission::{Admission, Caller};
use crate::blocks::terminal::CaptureRange;
use crate::session::close_replay::CloseAttempt;
use crate::session::launch::{Directory, Launch};
use crate::session::undo::UndoOwner;
use crate::session::{BuildTarget, CreateService, Focus, FocusStep, MovePane, SwapPanes, terminal};
use crate::{Error, Result, Server, connection, ports};
use kade_paths::directories;
use kade_protocol::api::block::{BlockEvent, CaptureFormat, PaneTarget};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, ClientRequest, FilesystemRequest, ServerRequest, SessionRequest,
    TerminalRequest, WindowRequest,
};
use kade_protocol::api::server::{REQUEST_LOG_LIMIT, RequestRecord};
use kade_protocol::api::session::{Cycle, SessionClose};
use kade_protocol::api::window::{LayoutEdit, WindowView};
use kade_protocol::filesystem::{MAX_FILE_CANDIDATES, MAX_MEDIA_PREVIEW_BYTES};
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_protocol::{ProcessRef, RequestId};
use kade_transport::local::UnixStream as Stream;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tracing::field::display;

#[derive(Default)]
pub(super) struct RequestLog(Mutex<VecDeque<RequestRecord>>);

impl RequestLog {
    pub(super) fn record(&self, operation: &'static str, failure: Option<&Error>) {
        let success = failure.is_none();
        tracing::debug!(
            operation,
            success,
            code = ?failure.map(Error::code),
            "Workspace request finished"
        );
        let mut records = self.0.lock().expect("request log");
        if records.len() == REQUEST_LOG_LIMIT {
            records.pop_front();
        }

        records.push_back(RequestRecord {
            unix_seconds: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            operation: operation.into(),
            success,
        });
    }
}

pub(super) fn trace_placement(id: RequestId, receipt: &PlacementReceipt) {
    let session = receipt.destination.session.map(display);
    tracing::debug!(
        request_id = %id,
        block = %receipt.terminal.process.block,
        session,
        revision = receipt.version.revision,
        "Terminal placement confirmed"
    );
}

fn preview(stream: &mut Stream, path: &str) -> Result<()> {
    use std::io::Read as _;

    let (mut file, mut left) = directories::open_preview(path, MAX_MEDIA_PREVIEW_BYTES)?;
    connection::json(stream, b'm', left)?;

    let mut buf = [0; FRAME_LIMIT];
    while left > 0 {
        let chunk = &mut buf[..left.min(FRAME_LIMIT)];
        file.read_exact(chunk)?;
        frame::write_frame(stream, b'o', chunk)?;
        left -= chunk.len();
    }

    Ok(())
}

fn reply_edit(stream: &mut Stream, result: Result<impl Serialize>) -> Result<()> {
    connection::json(stream, b't', result?)
}

fn reply_tabs(stream: &mut Stream, result: Result<Vec<WindowView>>) -> Result<()> {
    connection::rows(stream, b't', result?)
}

impl Server {
    pub(super) fn command(
        self: &Arc<Self>,
        access: &Admission,
        stream: &mut Stream,
        command: ApiRequest,
    ) -> Result<()> {
        let operation = command.method();
        let _span = tracing::debug_span!(
            "workspace",
            host_run = %self.epoch,
            remote = matches!(access.caller(), Caller::Device(_))
        )
        .entered();
        let result = self.execute(access, stream, command);
        self.request_log.record(operation, result.as_ref().err());
        result
    }

    fn execute(
        self: &Arc<Self>,
        access: &Admission,
        stream: &mut Stream,
        command: ApiRequest,
    ) -> Result<()> {
        match command {
            ApiRequest::Server(request) => self.server_request(stream, access, &request),
            ApiRequest::Session(request) => self.session_request(stream, access, request),
            ApiRequest::Window(request) => self.window_request(stream, access.caller(), request),
            ApiRequest::Block(request) => self.block_request(stream, access, request),
            ApiRequest::Client(request) => self.client_request(stream, access.caller(), request),
            ApiRequest::Terminal(request) => {
                self.terminal_request(stream, access.caller(), request)
            }
            ApiRequest::Filesystem(request) => self.filesystem_request(stream, request),
        }
    }

    fn server_request(
        &self,
        stream: &mut Stream,
        access: &Admission,
        request: &ServerRequest,
    ) -> Result<()> {
        match *request {
            ServerRequest::Status => connection::json(stream, b'm', self.sessions.status(access)),
            ServerRequest::Info => connection::json(stream, b'm', self.server_info()),
            ServerRequest::Logs => {
                let records = self.request_log.0.lock().expect("request log").clone();
                connection::rows(stream, b'm', records)
            }
            ServerRequest::Events { ports } => {
                return self.subscribe_events(stream, access, ports.as_ref());
            }
            ServerRequest::Wait { target, timeout_ms } => {
                return self.wait_for(stream, target, timeout_ms);
            }
        }?;
        Ok(frame::write_frame(stream, b'x', &[])?)
    }

    fn session_request(
        &self,
        stream: &mut Stream,
        access: &Admission,
        request: SessionRequest,
    ) -> Result<()> {
        let caller = access.caller();
        match request {
            SessionRequest::Inspect { id } => {
                connection::json(stream, b'm', self.sessions.inspect_session(id, access)?)
            }
            SessionRequest::FocusDirection {
                scope,
                direction,
                wrap,
            } => reply_edit(
                stream,
                self.sessions
                    .focus_relative(scope, FocusStep::Direction(direction), wrap.into()),
            ),
            SessionRequest::FocusNextPane { scope, wrap } => reply_edit(
                stream,
                self.sessions
                    .focus_relative(scope, FocusStep::Pane(Cycle::Next), wrap.into()),
            ),
            SessionRequest::FocusPreviousPane { scope, wrap } => reply_edit(
                stream,
                self.sessions
                    .focus_relative(scope, FocusStep::Pane(Cycle::Previous), wrap.into()),
            ),
            SessionRequest::FocusNextWindow { scope, wrap } => reply_edit(
                stream,
                self.sessions
                    .focus_relative(scope, FocusStep::Window(Cycle::Next), wrap.into()),
            ),
            SessionRequest::FocusPreviousWindow { scope, wrap } => reply_edit(
                stream,
                self.sessions.focus_relative(
                    scope,
                    FocusStep::Window(Cycle::Previous),
                    wrap.into(),
                ),
            ),
            SessionRequest::List { include_closed } => {
                connection::rows(stream, b'm', self.sessions.list_sessions(include_closed))
            }
            SessionRequest::Closed { client } => connection::rows(
                stream,
                b'm',
                self.sessions
                    .closed_sessions_for(UndoOwner { caller, client }),
            ),
            SessionRequest::Create {
                id,
                name,
                initial_windows,
            } => reply_edit(
                stream,
                self.sessions
                    .create_session(caller, id, name, initial_windows),
            ),
            SessionRequest::Rename { id, name } => {
                reply_edit(stream, self.sessions.rename_session(id, name))
            }
            SessionRequest::Delete { id } => self.sessions.delete_session(id),
            SessionRequest::Close {
                guard,
                client,
                id,
                close,
                at,
            } => reply_edit(
                stream,
                self.sessions.close_selection(CloseAttempt::session(
                    UndoOwner { caller, client },
                    SessionClose { id, close, at },
                    guard,
                )),
            ),
            SessionRequest::Move { id, before } => self.sessions.order_session(id, before),
        }?;
        Ok(frame::write_frame(stream, b'x', &[])?)
    }

    fn window_request(
        self: &Arc<Self>,
        stream: &mut Stream,
        caller: Caller,
        request: WindowRequest,
    ) -> Result<()> {
        let mut layout = |id, edit| reply_edit(stream, self.sessions.edit_layout(id, &edit));
        let build =
            |stream, id, target| reply_edit(stream, self.sessions.build_window(caller, id, target));
        let close_selection =
            |stream, attempt| reply_edit(stream, self.sessions.close_selection(attempt));
        match request {
            WindowRequest::Inspect { id } => {
                connection::json(stream, b'm', self.sessions.inspect_window(id)?)
            }
            WindowRequest::Create { id, layout, before } => {
                reply_edit(stream, self.sessions.adopt_window(id, layout, before))
            }
            WindowRequest::Build {
                request_id,
                session,
                inherit_from,
                window,
            } => build(
                stream,
                request_id,
                BuildTarget::New {
                    scope: session,
                    inherit_from,
                    window,
                },
            ),
            WindowRequest::Split {
                request_id,
                target,
                layout,
            } => build(stream, request_id, BuildTarget::Split { target, layout }),
            WindowRequest::Launch {
                request_id,
                target,
                cwd,
                argv,
                options,
            } => self.window_launch(
                stream,
                target,
                Launch {
                    caller,
                    id: request_id,
                    cwd: cwd.map(Directory::check),
                    argv,
                    options,
                },
            ),
            WindowRequest::Resize { id, resize } => layout(id, LayoutEdit::Split(resize)),
            WindowRequest::Layer { id, edit } => layout(id, LayoutEdit::Float(edit)),
            WindowRequest::Arrange {
                id,
                pane,
                target,
                placement,
            } => layout(
                id,
                LayoutEdit::Place {
                    pane,
                    target,
                    placement,
                },
            ),
            WindowRequest::Move { selection, before } => {
                self.sessions.move_windows(&selection, before)
            }
            WindowRequest::Transfer { selection, session } => {
                reply_tabs(stream, self.sessions.transfer_windows(&selection, session))
            }
            WindowRequest::Close {
                selection,
                guard,
                client,
                close,
                at,
            } => close_selection(
                stream,
                CloseAttempt::windows(UndoOwner { caller, client }, close, at, selection, guard),
            ),
            WindowRequest::Focus { window } => {
                reply_edit(stream, self.sessions.focus(window, Focus::Window))
            }
            WindowRequest::Rename { id, name } => self.sessions.rename_tab(id, name),
            WindowRequest::CloseBlocks {
                client,
                source,
                terminals,
                close,
                at,
            } => close_selection(
                stream,
                CloseAttempt::panes(UndoOwner { caller, client }, close, at, source, terminals),
            ),
        }?;
        Ok(frame::write_frame(stream, b'x', &[])?)
    }

    fn window_launch(
        self: &Arc<Self>,
        stream: &mut Stream,
        target: PaneTarget,
        launch: Launch,
    ) -> Result<()> {
        let request_id = launch.id;
        let placement = self.sessions.launch_pane(target, launch, None)?;
        trace_placement(request_id, &placement);
        connection::json(stream, b't', placement)
    }
}
