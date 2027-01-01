use super::{Change, WriterState};
use crate::blocks::Service;
use crate::blocks::terminal::TerminalProcess;
use crate::events::{PaneChange, WorkspaceEvent};
use crate::session::Workspace;
use crate::session::close_replay::{CloseAttempt, PendingClose};
use crate::session::directory::WindowRevision;
use crate::session::selection::Transfer;
use crate::session::terminal::{LaunchFocus, PendingPane};
use crate::session::undo::{UndoClose, UndoOwner};
use crate::{Error, Result};
use kade_protocol::api::catalog::{CatalogVersion, FocusRequest, RestoreReceipt};
use kade_protocol::api::session::{CloseTarget, SessionView};
use kade_protocol::api::window::WindowView;
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use kade_session::Presence;
use kade_session::validation::{CatalogError, validate_ownership, validate_sessions};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

pub(in crate::session) struct Edit {
    pub(super) draft: Arc<Workspace>,
    change: Change,
    pub(super) events: Vec<WorkspaceEvent>,
    pub(super) visibility: Vec<(Arc<TerminalProcess>, Presence)>,
    pub(super) expire: Vec<Arc<TerminalProcess>>,
    pub(super) close: Option<PendingClose>,
}

impl Edit {
    pub(super) const fn new(draft: Arc<Workspace>) -> Self {
        Self {
            draft,
            change: Change::Unchanged,
            events: Vec::new(),
            visibility: Vec::new(),
            expire: Vec::new(),
            close: None,
        }
    }

    pub(in crate::session) fn state(&self) -> &Workspace {
        &self.draft
    }

    pub(super) fn state_mut(&mut self) -> &mut Workspace {
        Arc::make_mut(&mut self.draft)
    }

    pub(super) fn validate(&self) -> Result<()> {
        let state = self.state();
        let pending = self.close.as_ref().map(|close| &close.change);
        let sessions = validate_sessions(
            state
                .session_entries()
                .chain(pending.and_then(UndoClose::session)),
        )?;
        let windows = state
            .directory
            .windows()
            .chain(state.closed_window_entries())
            .chain(pending.into_iter().flat_map(UndoClose::windows));
        validate_ownership(&sessions, windows, |tab, block| {
            let terminal = state
                .blocks
                .terminal(*block)
                .ok_or(CatalogError::MissingBlock)?;
            if terminal.scope.id() != tab.session {
                return Err(CatalogError::WrongOwner);
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(super) const fn change(&self) -> Change {
        self.change
    }

    pub(super) fn stage(&mut self, change: Change) -> &mut Workspace {
        let first_publication = self.change < Change::Live && change >= Change::Live;
        self.change = self.change.max(change);
        let draft = self.state_mut();
        if first_publication {
            draft.version.revision += 1;
        }
        draft
    }

    pub(in crate::session) fn order_session(
        &mut self,
        id: SessionId,
        before: Option<SessionId>,
    ) -> Result<()> {
        if self.state_mut().directory.order_session(id, before)? {
            self.stage(Change::Durable);
        }
        Ok(())
    }

    pub(in crate::session) fn rename_session(
        &mut self,
        id: SessionId,
        name: String,
    ) -> Result<SessionView> {
        if let Some(session) = self.state().directory.session(id)
            && session.view().name == name
        {
            return Ok(session.view().clone());
        }
        let entry = self
            .stage(Change::Durable)
            .directory
            .rename_session(id, name)?;
        self.announce(WorkspaceEvent::SessionRenamed(entry.clone()));
        Ok(entry)
    }

    pub(in crate::session) fn add_session(&mut self, session: SessionView) {
        self.stage(Change::Durable)
            .directory
            .add_session(session.clone());
        self.announce(WorkspaceEvent::SessionCreated(session));
    }

    pub(in crate::session) fn delete_session(&mut self, id: SessionId) -> Result<()> {
        let state = self.stage(Change::Durable);
        let entry = state.directory.remove_session(id)?;
        Arc::make_mut(&mut state.close_replay).invalidate(&BTreeSet::new(), Some(id));
        self.announce(WorkspaceEvent::SessionDeleted(entry.view().clone()));
        Ok(())
    }

    pub(in crate::session) fn transfer(&mut self, transfer: Transfer) {
        let events = transfer.apply(self.stage(Change::Durable));
        self.events.extend(events);
    }

    pub(in crate::session) fn revise_window(&mut self, revision: WindowRevision) -> Result<()> {
        revision.apply(self.stage(Change::Durable))
    }

    pub(in crate::session) fn replace_windows(&mut self, entries: Vec<WindowView>) {
        if !entries.iter().eq(self.state().directory.windows()) {
            self.stage(Change::Durable)
                .directory
                .replace_windows(entries);
        }
    }

    pub(in crate::session) fn request_focus(&mut self, block_id: BlockId) {
        let state = self.stage(Change::Live);
        state.focus = Some(FocusRequest {
            block_id,
            revision: state.version.revision,
        });
    }

    pub(in crate::session) fn register_pane(
        &mut self,
        pane: &PendingPane,
        after: Option<BlockId>,
    ) -> Result<()> {
        self.state().check_session(pane.scope().id())?;
        let change = if pane.process().is_interactive() {
            Change::Durable
        } else {
            Change::Live
        };
        let state = self.stage(change);
        pane.register(&mut state.blocks, after)?;
        state.directory.members_changed(pane.scope().id());
        if pane.focus() == LaunchFocus::Request {
            self.request_focus(pane.binding().process.block);
        }
        Ok(())
    }

    pub(in crate::session) fn place_pane(
        &mut self,
        pane: &PendingPane,
        after: Option<BlockId>,
        id: WindowId,
        entries: Vec<WindowView>,
    ) -> Result<WindowView> {
        let block = pane.binding().process.block;
        self.register_pane(pane, after)?;
        let directory = &mut self.stage(Change::Durable).directory;
        directory.replace_windows(entries);
        let window = directory.window(id).ok_or(Error::Missing("window"))?;
        if !window.layout.blocks.contains(&block) {
            return Err(CatalogError::Unplaced.into());
        }
        Ok(window.clone())
    }

    pub(in crate::session) fn assign_service(&mut self, block: BlockId, owner: Option<SessionId>) {
        let state = self.edit_service(block);
        state.blocks.place(block, owner.into());
        state.directory.members_changed(owner);
    }

    pub(in crate::session) fn rename_pane(
        &mut self,
        terminal: &ProcessRef,
        label: Option<String>,
    ) -> Result<()> {
        let block = self.state().target_block(terminal)?;
        if self
            .state_mut()
            .blocks
            .rename(block, label)
            .map_err(|_| Error::Missing("pane"))?
        {
            self.stage(Change::Durable);
        }
        Ok(())
    }

    pub(in crate::session) fn insert_service(
        &mut self,
        block: BlockId,
        owner: Option<SessionId>,
        service: Service,
    ) -> Result<()> {
        self.state().check_listener_port(service.listener_port())?;
        let state = self.stage(service_change(&service));
        state.blocks.insert_service(block, owner.into(), service)?;
        state.directory.members_changed(owner);
        Ok(())
    }

    pub(in crate::session) fn remove_service(&mut self, block: BlockId) {
        self.edit_service(block).blocks.remove_service(block);
    }

    fn edit_service(&mut self, block: BlockId) -> &mut Workspace {
        let service = self
            .state()
            .blocks
            .service(block)
            .expect("registered service");
        let owner = service.scope.id();
        let state = self.stage(service_change(&service.value));
        state.directory.members_changed(owner);
        state
    }

    pub(in crate::session) fn retire_terminal(&mut self, block: BlockId) -> Result<()> {
        self.stage(Change::Durable)
            .blocks
            .close(block)
            .ok_or(Error::Missing("block"))?;
        self.publish_presence(block);
        Ok(())
    }

    pub(in crate::session) fn announce(&mut self, event: WorkspaceEvent) {
        self.events.push(event);
    }

    fn publish_presence(&mut self, block: BlockId) {
        let terminal = self
            .state()
            .blocks
            .terminal(block)
            .expect("registered terminal");
        let binding = terminal.binding.clone();
        let session = terminal.scope.id();
        let presence = terminal.presence;
        let shell = Arc::clone(&terminal.value);
        self.state_mut().directory.members_changed(session);
        if presence == Presence::Closing {
            self.expire.push(Arc::clone(&shell));
        }
        self.visibility.push((shell, presence));
        let change = match presence {
            Presence::Listed => PaneChange::Restored,
            Presence::Held(_) | Presence::Closing => PaneChange::Closed,
        };
        self.announce(WorkspaceEvent::Pane {
            binding,
            session,
            change,
        });
    }

    pub(in crate::session) fn close(
        &mut self,
        attempt: CloseAttempt,
    ) -> Result<Option<CatalogVersion>> {
        if let Some(version) = attempt.replay(self.state())? {
            return Ok(Some(version));
        }
        let state = self.stage(Change::Durable);
        let group = attempt.hold(state)?;
        if !matches!(group.change, UndoClose::Panes(_)) {
            state
                .file_windows
                .retain(|files| !group.change.windows().iter().any(|tab| tab.id == files.id));
        }
        let session = group.change.session();
        Arc::make_mut(&mut state.close_replay)
            .invalidate(&group.blocks, session.map(|view| view.id));
        for block in group.blocks {
            self.publish_presence(block);
        }
        if let Some(session) = session {
            self.announce(WorkspaceEvent::SessionClosed(session.clone()));
        }
        self.close = Some(PendingClose {
            attempt,
            change: group.change,
        });
        Ok(None)
    }

    pub(in crate::session) fn restore_undo(
        &mut self,
        writer: &WriterState,
        caller: UndoOwner,
        target: CloseTarget,
    ) -> Result<RestoreReceipt> {
        let restored = self
            .stage(Change::Durable)
            .restore_undo(writer, caller, target)?;
        for block in restored.terminals {
            self.publish_presence(block);
        }
        if let Some(session) = restored.session {
            self.announce(WorkspaceEvent::SessionRestored(session));
        }
        let state = self.state_mut();
        let receipt = RestoreReceipt {
            version: state.version,
            windows: restored.windows,
        };
        state.remember_undo(caller, restored.reservation, &receipt);
        Ok(receipt)
    }

    pub(in crate::session) fn expire_undo(&mut self) {
        let now = Instant::now();
        if self
            .state()
            .next_undo_deadline()
            .is_none_or(|deadline| deadline > now)
        {
            return;
        }
        self.expire = self.stage(Change::Internal).expire_undo(now);
    }
}

const fn service_change(service: &Service) -> Change {
    if service.restartable_tunnel().is_some() {
        Change::Durable
    } else {
        Change::Live
    }
}
