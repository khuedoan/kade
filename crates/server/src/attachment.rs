//! Resolve an uncertain launch as a viewer of the exact process that the host started.

use crate::admission::Caller;
use crate::session::launch::{Directory, Launch};
use crate::{Error, Result, Server};
use kade_protocol::api::block::LaunchOptions;
use kade_protocol::api::framing::launch;
use kade_protocol::terminal::AttachMode;
use kade_transport::local::UnixStream as Stream;
use std::sync::Arc;

impl Server {
    pub(super) fn launch_and_attach(
        self: &Arc<Self>,
        caller: Caller,
        stream: &mut Stream,
        data: &[u8],
    ) -> Result<()> {
        let request = match launch::decode(data, self.epoch).map_err(Error::from) {
            Ok(request) => request,
            Err(error) => {
                return Ok(launch::reject(stream, error.code(), &error.to_string())?);
            }
        };
        let _span = tracing::debug_span!(
            "attach",
            host_run = %self.epoch,
            remote = matches!(caller, Caller::Device(_))
        )
        .entered();
        let id = request.request_id;
        let creating = request.create.is_some();
        let create = request
            .create
            .map(|create| (create.target, create.cwd.map(Directory::check), create.grid));
        let result = if let Some((target, cwd, grid)) = create {
            self.sessions
                .launch_pane(
                    target,
                    Launch {
                        caller,
                        id,
                        cwd,
                        argv: None,
                        options: LaunchOptions::default(),
                    },
                    Some(grid),
                )
                .map(|receipt| (AttachMode::Active, receipt))
        } else {
            self.sessions
                .resolve_launch(caller, id, request.tab, &request.pane)
                .map(|receipt| (AttachMode::Watch, receipt))
        }
        .and_then(|(mode, placement)| {
            let shell = self.sessions.visible_terminal(placement.terminal.process)?;
            Ok((mode, placement, shell))
        });
        if creating {
            self.request_log
                .record("window.launch", result.as_ref().err());
        }
        let (mode, placement, shell) = match result {
            Ok(started) => started,
            Err(error) => {
                return Ok(launch::reject(stream, error.code(), &error.to_string())?);
            }
        };
        super::dispatch::trace_placement(id, &placement);
        launch::acknowledge(stream, id, placement)?;
        self.attach_shell(stream, &shell, mode.into())
    }
}
