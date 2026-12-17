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

impl Host {
    /// Close the selected session by ID and retry a lost reply once.
    ///
    /// # Errors
    /// Reject a stale selection, a changed host run or an invalid reply.
    pub fn close_selected_session(
        &self,
        selection: SessionClose,
        client: Option<ClientId>,
    ) -> Result<()> {
        let command = ApiRequest::Session(SessionRequest::close_with_guard(
            selection,
            client,
            SessionCloseGuard::Selection,
        ));
        retry_after_disconnect(|| {
            self.workspace_request_in_epoch(&command, Some(selection.at.epoch))?
                .closed()?;
            Ok(())
        })
    }

    /// Close the selected panes with one Undo record.
    ///
    /// # Errors
    /// Fail on an unavailable resource, canceled request or invalid receipt.
    pub(crate) fn close_panes(
        &self,
        request: &StructureRequest,
        items: Vec<PaneClose>,
    ) -> Result<CloseEvent> {
        let name = match items.as_slice() {
            [] => return Err(WorkspaceError::Invalid("pane selection").into()),
            [pane] => pane.title.clone(),
            many => format!("{} panes", many.len()),
        };
        let (panes, terminals) = items
            .into_iter()
            .map(|pane| (pane.process.block, pane.process))
            .unzip();
        let close = close_id();
        request.wait()?;
        let id = request.tab();
        let command = ApiRequest::Window(WindowRequest::CloseBlocks {
            client: Some(self.client_id()),
            source: id,
            terminals,
            close,
            at: request.version(),
        });
        self.close_group(
            request.epoch(),
            &command,
            UndoTarget::Panes { id, panes, close },
            name,
        )
    }

    fn close_group(
        &self,
        epoch: BootId,
        command: &ApiRequest,
        target: UndoTarget,
        name: String,
    ) -> Result<CloseEvent> {
        let (started, receipt) = retry_after_disconnect(|| {
            let started = Instant::now();
            let receipt = self
                .workspace_request_in_epoch(command, Some(epoch))?
                .closed()?;
            Ok((started, receipt))
        })?;
        let CloseReceipt {
            version,
            undo_before_ms,
            ..
        } = receipt;
        let expires = undo_before_ms
            .and_then(|millis| started.checked_add(Duration::from_millis(millis.get())));
        Ok(CloseEvent {
            target,
            name,
            version,
            expires,
        })
    }

    /// Look up one close in the command line history and restore that reservation.
    ///
    /// # Errors
    /// Reject an empty history, a stale reservation, a changed host run, or an invalid reply.
    pub fn undo_recent(&self, selector: UndoSelector) -> Result<RestoreReceipt> {
        let lookup = ApiRequest::Client(ClientRequest::ResolveUndo {
            client: None,
            selector,
        });
        let reply = self.workspace_request(&lookup)?;
        let epoch = reply.host.epoch;
        let target: ResolvedClose = reply.one(b'm')?;
        if target.version.epoch != epoch {
            return Err(Error::ReceiptRun);
        }
        let window = match selector {
            UndoSelector::Latest => None,
            UndoSelector::Window(id) => Some(id),
        };
        if target.window != window {
            return Err(Error::ReceiptTarget("window"));
        }

        let receipt = self.request_undo(None, epoch, CloseTarget::Resolved(target))?;
        if receipt.version.revision <= target.version.revision {
            return Err(Error::ReceiptRevision);
        }
        if window.is_some_and(|id| !matches!(&receipt.windows[..], [tab] if tab.id == id)) {
            return Err(Error::ReceiptTarget("window"));
        }
        Ok(receipt)
    }

    /// Restore the selected session reservation and retry a lost reply once.
    ///
    /// # Errors
    /// Reject an expired reservation, a changed host run or an invalid receipt.
    pub fn undo_session(
        &self,
        selection: SessionClose,
        client: Option<ClientId>,
    ) -> Result<RestoreReceipt> {
        let undo = UndoRequest {
            epoch: selection.at.epoch,
            target: UndoTarget::Session {
                selection,
                pane: None,
            },
        };
        self.undo_as(&undo, client)
    }

    /// Restore resources on their original run.
    ///
    /// # Errors
    /// Reject a restarted host or a reply for a different set of resources.
    pub fn undo(&self, undo: &UndoRequest) -> Result<RestoreReceipt> {
        self.undo_as(undo, Some(self.client_id()))
    }

    fn undo_as(&self, undo: &UndoRequest, client: Option<ClientId>) -> Result<RestoreReceipt> {
        let UndoRequest { epoch, target } = undo;
        let request = match target {
            UndoTarget::Session { selection, .. } => {
                if selection.at.epoch != *epoch {
                    return Err(Error::ReceiptRun);
                }
                CloseTarget::Session(*selection)
            }
            UndoTarget::Tabs { close, .. } => CloseTarget::Selection(*close),
            UndoTarget::Panes { close, .. } => CloseTarget::Blocks(*close),
        };
        let receipt = self.request_undo(client, *epoch, request)?;
        if !target.matches(&receipt.windows) {
            return Err(Error::ReceiptTarget("window"));
        }
        Ok(receipt)
    }

    fn request_undo(
        &self,
        client: Option<ClientId>,
        epoch: BootId,
        target: CloseTarget,
    ) -> Result<RestoreReceipt> {
        let command = ApiRequest::Client(ClientRequest::UndoClose { client, target });
        let receipt: RestoreReceipt = retry_after_disconnect(|| {
            self.workspace_request_in_epoch(&command, Some(epoch))?
                .one(b't')
        })?;
        if receipt.version.epoch != epoch {
            return Err(Error::ReceiptRun);
        }
        WindowView::validate_set(&receipt.windows)?;
        Ok(receipt)
    }
}

fn retry_after_disconnect<T>(attempt: impl Fn() -> Result<T>) -> Result<T> {
    match attempt() {
        Err(error) if error.disconnected() => attempt(),
        result => result,
    }
}

/// Restored windows in focus order, with the original viewer's terminal where available.
pub struct Restored {
    /// First revision at which the restored resources can be attached.
    pub version: CatalogVersion,
    /// Closing a whole session restores its scope even when empty.
    pub session: Option<SessionId>,
    /// Additional windows are needed only for an explicit multi-window selection.
    pub windows: Vec<(WindowView, Option<BlockId>)>,
}

impl UndoTarget {
    pub(super) const fn id(&self) -> CloseId {
        match self {
            Self::Session { selection, .. } => selection.close,
            Self::Tabs { close, .. } | Self::Panes { close, .. } => *close,
        }
    }

    fn matches(&self, tabs: &[WindowView]) -> bool {
        match self {
            Self::Session { selection, .. } => {
                tabs.iter().all(|entry| entry.session == Some(selection.id))
            }
            Self::Tabs { focus, .. } => {
                !tabs.is_empty()
                    && tabs
                        .iter()
                        .all(|entry| focus.iter().any(|(id, _)| *id == entry.id))
            }
            Self::Panes { id, panes, .. } => {
                matches!(tabs, [entry] if entry.id == *id && panes.iter().any(|pane|entry.layout.blocks.contains(pane)))
            }
        }
    }

    /// Project a verified reply into windows to display. Never redirect pending
    /// input to a different pane when the original selection has disappeared.
    #[must_use]
    pub fn restored(&self, receipt: RestoreReceipt) -> Restored {
        let RestoreReceipt {
            version,
            windows: mut tabs,
        } = receipt;
        let session = match self {
            Self::Session { selection, .. } => Some(selection.id),
            _ => None,
        };
        let mut windows = Vec::with_capacity(tabs.len());
        if !tabs.is_empty() {
            let pane = self.pane();
            let selected = pane.and_then(|block| {
                tabs.iter()
                    .position(|tab| tab.layout.blocks.contains(&block))
            });
            windows.push((tabs.remove(selected.unwrap_or_default()), pane));
            if let Self::Tabs { focus, .. } = self {
                windows.extend(tabs.into_iter().map(|tab| {
                    let previous = focus
                        .iter()
                        .find(|(id, _)| *id == tab.id)
                        .map(|(_, block)| *block)
                        .filter(|block| tab.layout.blocks.contains(block));
                    (tab, previous)
                }));
            }
        }
        Restored {
            version,
            session,
            windows,
        }
    }

    pub(super) fn pane(&self) -> Option<BlockId> {
        match self {
            Self::Session { pane, .. } => *pane,
            Self::Panes { panes, .. } => panes.first().copied(),
            Self::Tabs { focus, .. } => focus.first().map(|(_, p)| *p),
        }
    }
}
