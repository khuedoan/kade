use crate::admission::Admission;
use crate::blocks::terminal::{CaptureRange, Finished, TerminalProcess};
use crate::session::terminal::LivePane;
use crate::session::{RunningTerminal, Sessions, Workspace};
use crate::{Error, Result, Server};
use kade_protocol::api::block::{
    BlockDescriptor, BlockLocation, CaptureFormat, TerminalBinding, TerminalInfo, TerminalResource,
};
use kade_protocol::api::catalog::{Catalog, WorkspaceSnapshot};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::server::{ServerInfo, ServerStatus};
use kade_protocol::api::session::{SessionInfo, SessionScope};
use kade_protocol::api::window::WindowView;
use kade_protocol::names::{Candidate, resolve_id};
use kade_protocol::{BlockId, ErrorCode, ProcessRef, SessionId, WindowId, update};
use kade_session::Presence;
use std::sync::Arc;

pub(crate) enum Terminal {
    Live(Arc<TerminalProcess>),
    Finished(Arc<Finished>),
}

impl Workspace {
    fn describe_terminal(&self, terminal: &RunningTerminal) -> BlockDescriptor {
        let pane = TerminalResource::from(terminal);
        let location = self
            .directory
            .windows()
            .find_map(|window| BlockLocation::find(window, pane.block_id));
        BlockDescriptor::terminal(&pane, terminal.binding.process, location)
    }

    pub(crate) fn resolve_terminal(&self, selector: &str) -> Result<TerminalBinding> {
        let live = self.blocks.listed().map(|pane| Candidate {
            id: pane.binding.process.block,
            handle: Some(pane.binding.name.as_str()),
            label: pane.label.as_deref(),
        });
        let retained = self.completed.iter().rev().map(|(job, _)| Candidate {
            id: job.process.block,
            handle: Some(job.name.as_str()),
            label: None,
        });
        let id = resolve_id("block", selector, live.chain(retained))?;

        if let Some(terminal) = self.blocks.listed_terminal(id) {
            return Ok(terminal.binding.clone());
        }
        self.completed
            .iter()
            .rev()
            .find(|(job, _)| job.process.block == id)
            .map(|(job, _)| job.clone())
            .ok_or_else(|| ErrorCode::UnknownTerminal.into())
    }

    pub(crate) fn live_pane(&self, name: &str) -> Result<LivePane> {
        let terminal = self
            .blocks
            .named(name)
            .filter(|entry| entry.presence == Presence::Listed)
            .ok_or(ErrorCode::UnknownTerminal)?;
        Ok(LivePane {
            binding: terminal.binding.clone(),
            shell: Arc::clone(&terminal.value),
        })
    }

    pub(crate) fn pane_session(&self, process: ProcessRef) -> Option<SessionId> {
        self.blocks.resolve(process)?.scope.id()
    }

    pub(crate) fn visible_terminal(&self, process: ProcessRef) -> Result<&RunningTerminal> {
        let terminal = self.blocks.resolve(process).ok_or(Error::Replaced)?;
        if terminal.presence != Presence::Listed {
            return Err(ErrorCode::UnknownTerminal.into());
        }
        Ok(terminal)
    }

    pub(crate) fn terminal(&self, process: ProcessRef) -> Result<Terminal> {
        if let Some(terminal) = self.blocks.resolve(process) {
            return Ok(Terminal::Live(Arc::clone(&terminal.value)));
        }
        self.completed
            .iter()
            .find(|(job, _)| job.process == process)
            .map(|(_, job)| Terminal::Finished(Arc::clone(job)))
            .ok_or(Error::Missing("terminal process"))
    }
}

impl Sessions {
    pub(crate) fn status(&self, access: &Admission) -> ServerStatus {
        let state = self.read();
        ServerStatus {
            version: state.version,
            sessions: state.directory.sessions().len(),
            windows: state.directory.window_count(),
            terminals: state.blocks.listed().count(),
            services: state.services(access).count(),
        }
    }

    pub(crate) fn inspect_session(&self, id: SessionId, access: &Admission) -> Result<SessionInfo> {
        let state = self.read();
        let session = state
            .directory
            .session(id)
            .ok_or(Error::Missing("session"))?;
        let name = session.view().name.clone();
        let members = session.windows().iter();
        let active_window = members
            .clone()
            .find(|window| window.focus.is_active)
            .map(|window| window.id);
        let windows = members.map(|window| window.id).collect();
        let terminals = state
            .blocks
            .listed()
            .filter(|pane| pane.scope == SessionScope::Named(id))
            .map(|pane| pane.binding.process.block);
        let services = state
            .services(access)
            .filter(|view| view.session == Some(id))
            .map(|view| view.block_id);
        let blocks = terminals.chain(services).collect();
        drop(state);
        Ok(SessionInfo {
            id,
            name,
            active_window,
            windows,
            blocks,
        })
    }

    pub(crate) fn inspect_window(&self, id: WindowId) -> Result<WindowView> {
        self.read()
            .directory
            .window(id)
            .cloned()
            .ok_or(Error::Missing("window"))
    }

    pub(crate) fn list_blocks(
        &self,
        access: &Admission,
        session: Option<SessionId>,
    ) -> Result<Vec<BlockDescriptor>> {
        let state = self.read();
        state.check_session(session)?;
        Ok(state
            .blocks
            .listed()
            .map(|pane| state.describe_terminal(pane))
            .chain(state.services(access).map(BlockDescriptor::from))
            .filter(|block| session.is_none() || block.session == session)
            .collect())
    }

    pub(crate) fn inspect_block(
        &self,
        access: &Admission,
        block: BlockId,
    ) -> Result<BlockDescriptor> {
        let state = self.read();
        if let Some(pane) = state.blocks.listed_terminal(block) {
            return Ok(state.describe_terminal(pane));
        }
        let service = state.service(access, block)?;
        Ok(service.value.view(block, service.scope.id()).into())
    }

    pub(crate) fn terminal(&self, target: ProcessRef) -> Result<Terminal> {
        self.read().terminal(target)
    }

    pub(crate) fn visible_terminal(&self, target: ProcessRef) -> Result<Arc<TerminalProcess>> {
        self.read()
            .visible_terminal(target)
            .map(|entry| Arc::clone(&entry.value))
    }

    pub(crate) fn terminals(&self) -> Vec<TerminalInfo> {
        self.read()
            .blocks
            .terminals()
            .map(|entry| TerminalInfo {
                terminal: entry.binding.clone(),
                pid: entry.value.pid,
                attachments: entry.value.attachments(),
            })
            .collect()
    }

    pub(crate) fn capture_terminal(
        &self,
        terminal: ProcessRef,
        format: CaptureFormat,
        range: CaptureRange,
    ) -> Result<Vec<u8>> {
        match self.terminal(terminal)? {
            Terminal::Live(shell) => Ok(shell.capture(format, range)?),
            Terminal::Finished(finished) => Ok(finished.capture(format, range)?.to_vec()),
        }
    }
}

impl Server {
    pub(crate) fn server_info(&self) -> ServerInfo {
        ServerInfo {
            protocol: WORKSPACE_PROTOCOL,
            epoch: self.epoch,
            host_name: self.name.clone(),
            host_build: update::build(),
        }
    }

    pub(crate) fn catalog_update(
        &self,
        previous: Option<u64>,
        access: &Admission,
    ) -> Option<WorkspaceSnapshot> {
        let state = self.sessions.next_revision(previous)?;
        let version = state.version;
        let panes: Vec<_> = state.blocks.listed().map(TerminalResource::from).collect();
        let services = state.services(access).collect();
        let focus = state.focus.clone();
        let sessions = state.directory.sessions().cloned().collect();
        let windows = state.directory.catalog_windows().cloned().collect();

        let info = self.server_info();
        let catalog = Catalog {
            protocol: info.protocol,
            version,
            focus: focus
                .filter(|request| panes.iter().any(|pane| pane.block_id == request.block_id)),
            terminals: panes,
            file_windows: state.file_windows.clone(),
            services,

            host_build: info.host_build,
            host_name: info.host_name,
            split_policy: state.settings.split_policy,
            undo_seconds: state.settings.undo_seconds,
            sessions,
        };

        Some(WorkspaceSnapshot { catalog, windows })
    }
}
