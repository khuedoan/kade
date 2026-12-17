//! Confirm close and Undo on the run that owns the resources.

use super::Workspace;
use crate::api::close_id;
use crate::host::Host;
use crate::host::order::Turn;
use crate::session::ViewId;
use crate::session::structure::{PaneClose, Rejection, StructureRequest};
use crate::{Error, Result};
use kade_protocol::api::catalog::{CatalogVersion, CloseReceipt, RestoreReceipt};
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::request::{ApiRequest, ClientRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::{
    CloseTarget, ResolvedClose, SessionClose, SessionCloseGuard, UndoSelector,
};
use kade_protocol::api::window::{WindowCloseGuard, WindowContents, WindowView};
use kade_protocol::{BlockId, BootId, ClientId, CloseId, ProcessRef, SessionId, WindowId};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// A confirmed close and the information needed to undo it.
pub struct CloseEvent {
    /// The resources to restore.
    pub target: UndoTarget,
    /// Display name of the closed selection.
    pub name: String,
    /// First revision that includes the close.
    pub version: CatalogVersion,
    /// Client deadline derived from the host's original reservation.
    pub expires: Option<Instant>,
}

/// The resources to restore and the previous focus within them.
#[derive(Clone)]
pub enum UndoTarget {
    /// A session, including empty sessions.
    Session {
        /// Exact close to restore.
        selection: SessionClose,
        /// Previously focused terminal.
        pane: Option<BlockId>,
    },
    /// A selection closed in one operation.
    Tabs {
        /// Identity of the close operation.
        close: CloseId,
        /// Original tab and pane pairs in focus order.
        focus: Vec<(WindowId, BlockId)>,
    },
    /// A selection of panes from one tab.
    Panes {
        /// Original tab.
        id: WindowId,
        /// Closed terminals in focus order.
        panes: Vec<BlockId>,
        /// Identity of this close.
        close: CloseId,
    },
}

/// One attempt to restore a selection on the host that closed it.
pub struct UndoRequest {
    /// Host run that owns the reservation.
    pub epoch: BootId,
    /// Resources and focus to restore.
    pub target: UndoTarget,
}

/// A close ordered after all input already sent by this view.
pub struct GroupClose {
    pub(super) view: ViewId,
    version: CatalogVersion,
    turn: Turn,
    name: String,
    group: Group,
}

enum Group {
    Session {
        id: SessionId,
        pane: Option<BlockId>,
    },
    Tabs {
        active: WindowId,
        tabs: Vec<TabClose>,
    },
}

/// One reviewed tab and the focus to restore on Undo.
pub struct TabClose {
    id: WindowId,
    contents: WindowContents,
    focus: BlockId,
}

impl TabClose {
    /// The reviewed tab.
    #[must_use]
    pub const fn id(&self) -> WindowId {
        self.id
    }

    /// Processes to display in the confirmation dialog.
    #[must_use]
    pub fn terminals(&self) -> &[ProcessRef] {
        &self.contents.terminals
    }

    fn current(&self, view: &Workspace) -> bool {
        let matches = |window: &WindowView| {
            self.contents
                .matches(window, |process| view.process_name(process).is_some())
        };
        view.tab(self.id).is_some_and(matches)
            && view.visible_tab(self.id).as_deref().is_some_and(matches)
    }
}

impl Workspace {
    fn reserve_close(&self, name: String, group: Group) -> Result<GroupClose, Rejection> {
        let version = *self.live_version().ok_or(Rejection::Disconnected)?;
        let order = self.input_order().ok_or(Rejection::Disconnected)?;
        let turn = order.command().map_err(|_| Rejection::Full)?;
        Ok(GroupClose {
            view: self.viewport.id,
            version,
            turn,
            name,
            group,
        })
    }

    /// Reserve an entire session, including an empty one, for a single close.
    ///
    /// # Errors
    /// Reject a missing session, a disconnected view or an unavailable input fence.
    pub fn close_session(
        &self,
        id: SessionId,
        pane: Option<BlockId>,
    ) -> Result<GroupClose, Rejection> {
        let name = self.session_name(id).ok_or(Rejection::SessionClosed)?;
        self.reserve_close(name.to_owned(), Group::Session { id, pane })
    }

    /// Capture all processes in a live tab before showing a close confirmation.
    ///
    /// # Errors
    /// Reject a missing tab, an unknown process or a disconnected view.
    pub fn review_tab(
        &self,
        id: WindowId,
        focus: Option<ProcessRef>,
    ) -> Result<TabClose, Rejection> {
        self.live_version().ok_or(Rejection::Disconnected)?;
        let tab = self.tab(id).ok_or(Rejection::TabChanged)?;
        let contents =
            WindowContents::capture(tab, |block| self.live_block(block).map(|info| info.process))
                .ok_or(Rejection::TabChanged)?;
        let focus = focus
            .filter(|process| contents.terminals.contains(process))
            .map_or(tab.focus.focused_block_id, |process| process.block);
        Ok(TabClose {
            id,
            contents,
            focus,
        })
    }

    /// Reserve reviewed tabs in selection order and remember which one to focus after Undo.
    ///
    /// # Errors
    /// Reject a stale or repeated tab, a disconnected view or an unavailable input fence.
    pub fn close_tabs(
        &self,
        active: WindowId,
        tabs: Vec<TabClose>,
        name: String,
    ) -> Result<GroupClose, Rejection> {
        self.live_version().ok_or(Rejection::Disconnected)?;
        let mut seen = HashSet::with_capacity(tabs.len());
        if tabs.is_empty()
            || !tabs
                .iter()
                .all(|tab| seen.insert(tab.id) && tab.current(self))
        {
            return Err(Rejection::TabChanged);
        }
        self.reserve_close(name, Group::Tabs { active, tabs })
    }
}

impl GroupClose {
    /// Wait for earlier input on a worker and return the originating run with the receipt.
    pub fn execute(self, host: &Host) -> (BootId, Result<CloseEvent>) {
        self.turn.wait();
        let client = Some(host.client_id());
        let (command, target) = match self.group {
            Group::Session { id, pane } => {
                let selection = SessionClose {
                    id,
                    close: close_id(),
                    at: self.version,
                };
                (
                    ApiRequest::Session(SessionRequest::close(selection, client)),
                    UndoTarget::Session { selection, pane },
                )
            }
            Group::Tabs { active, tabs } => {
                let selection = tabs.iter().map(TabClose::id).collect();
                let mut focus: Vec<_> = tabs.iter().map(|tab| (tab.id, tab.focus)).collect();
                let contents = tabs.into_iter().map(|tab| (tab.id, tab.contents)).collect();
                if let Some(index) = focus.iter().position(|(id, _)| *id == active) {
                    focus.swap(0, index);
                }
                let close = close_id();
                (
                    ApiRequest::Window(WindowRequest::Close {
                        guard: WindowCloseGuard::Contents(contents),
                        selection,
                        client,
                        close,
                        at: self.version,
                    }),
                    UndoTarget::Tabs { close, focus },
                )
            }
        };
        (
            self.version.epoch,
            host.close_group(self.version.epoch, &command, target, self.name),
        )
    }
}
