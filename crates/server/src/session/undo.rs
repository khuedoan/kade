//! A close holds one group of resources until its caller restores it or its deadline passes.

mod restore;

use super::directory::NamedSession;
use crate::admission::Caller;
use crate::blocks::terminal::TerminalProcess;
use crate::session::undo_block::ClosedPanes;
use crate::session::{Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::session::{
    CloseTarget, ClosedSession, ResolvedClose, SessionClose, SessionView,
};
use kade_protocol::api::window::WindowView;
use kade_protocol::{CloseId, SessionId};
use kade_session::{BlockId, ClientId, CloseGroup, SessionScope, WindowId};
use std::collections::BTreeSet;
use std::slice;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct UndoOwner {
    pub(crate) caller: Caller,
    pub(crate) client: Option<ClientId>,
}

#[derive(Clone)]
pub(crate) struct UndoEntry {
    pub(crate) owner: UndoOwner,
    version: CatalogVersion,
    expires: Instant,
    pub(crate) change: UndoClose,
}

pub(super) struct ClosedGroup {
    pub(super) change: UndoClose,
    pub(super) blocks: BTreeSet<BlockId>,
}

#[derive(Clone)]
pub(crate) enum UndoClose {
    Session(SessionClose, NamedSession),
    Windows(CloseId, Vec<WindowView>),
    Panes(ClosedPanes),
}

#[derive(Clone, Copy)]
pub(super) struct UndoReservation {
    version: CatalogVersion,
    group: UndoGroup,
}

#[derive(Clone, Copy)]
enum UndoGroup {
    Session(SessionClose),
    Windows(CloseId),
    Panes(CloseId),
}

pub(super) const fn expired(target: CloseTarget) -> Error {
    Error::Expired(match target {
        CloseTarget::Resolved(ResolvedClose {
            window: Some(_), ..
        }) => "window",
        CloseTarget::Resolved(_) => "close",
        CloseTarget::Session(_) => "session",
        CloseTarget::Selection(_) => "selection",
        CloseTarget::Blocks(_) => "pane",
    })
}

impl UndoReservation {
    pub(super) const fn id(self) -> CloseId {
        match self.group {
            UndoGroup::Session(selection) => selection.close,
            UndoGroup::Windows(id) | UndoGroup::Panes(id) => id,
        }
    }

    pub(super) const fn session(self) -> Option<SessionId> {
        match self.group {
            UndoGroup::Session(selection) => Some(selection.id),
            UndoGroup::Windows(_) | UndoGroup::Panes(_) => None,
        }
    }

    pub(super) fn matches(self, target: CloseTarget) -> bool {
        match target {
            CloseTarget::Resolved(close) => {
                self.version == close.version
                    && (close.window.is_none() || matches!(self.group, UndoGroup::Windows(_)))
            }
            CloseTarget::Session(selection) => {
                matches!(self.group, UndoGroup::Session(current) if selection == current)
            }
            CloseTarget::Selection(id) => {
                matches!(self.group, UndoGroup::Windows(current) if id == current)
            }
            CloseTarget::Blocks(id) => {
                matches!(self.group, UndoGroup::Panes(current) if id == current)
            }
        }
    }
}

impl UndoClose {
    pub(super) const fn group(&self) -> CloseGroup {
        match self {
            Self::Session(_, session) => CloseGroup::Session(session.view().id),
            Self::Windows(id, _) => CloseGroup::Windows(*id),
            Self::Panes(panes) => CloseGroup::Panes(panes.id),
        }
    }

    pub(super) fn windows(&self) -> &[WindowView] {
        match self {
            Self::Session(_, session) => session.windows(),
            Self::Windows(_, windows) => windows,
            Self::Panes(_) => &[],
        }
    }

    fn reserved(&self) -> &[WindowView] {
        match self {
            Self::Panes(partial) => slice::from_ref(&partial.original),
            Self::Windows(..) | Self::Session(..) => self.windows(),
        }
    }

    pub(super) const fn session(&self) -> Option<&SessionView> {
        if let Self::Session(_, session) = self {
            Some(session.view())
        } else {
            None
        }
    }
}

impl UndoEntry {
    pub(super) const fn reservation(&self) -> UndoReservation {
        let group = match &self.change {
            UndoClose::Session(selection, _) => UndoGroup::Session(*selection),
            UndoClose::Windows(id, _) => UndoGroup::Windows(*id),
            UndoClose::Panes(panes) => UndoGroup::Panes(panes.id),
        };
        UndoReservation {
            version: self.version,
            group,
        }
    }

    pub(super) fn new(
        owner: UndoOwner,
        change: UndoClose,
        version: CatalogVersion,
        grace: Duration,
    ) -> Self {
        Self {
            owner,
            change,
            version,
            expires: Instant::now() + grace,
        }
    }

    pub(super) fn remove_block(&mut self, block: BlockId, emptied: Option<CloseGroup>) -> bool {
        match &mut self.change {
            UndoClose::Panes(partial) => {
                emptied != Some(CloseGroup::Panes(partial.id))
                    && Workspace::remove_from_layout(&mut partial.original, block)
            }
            UndoClose::Session(_, session) => {
                session.remove_block(block);
                true
            }
            UndoClose::Windows(_, windows) => {
                windows.retain_mut(|tab| Workspace::remove_from_layout(tab, block));
                !windows.is_empty()
            }
        }
    }
}

impl Workspace {
    pub(super) fn closed_sessions(&self) -> impl Iterator<Item = &SessionView> {
        self.undo.iter().filter_map(|item| item.change.session())
    }

    pub(super) fn closed_window_entries(&self) -> impl Iterator<Item = &WindowView> {
        self.undo.iter().flat_map(|entry| entry.change.windows())
    }

    pub(super) fn partial_windows(&self) -> impl Iterator<Item = &WindowView> {
        self.undo.iter().filter_map(|entry| match &entry.change {
            UndoClose::Panes(partial) => Some(&partial.original),
            _ => None,
        })
    }

    pub(super) fn reserved_windows(&self) -> impl Iterator<Item = &WindowView> {
        self.undo.iter().flat_map(|entry| entry.change.reserved())
    }

    pub(super) fn has_closed_tab(&self, id: WindowId) -> bool {
        self.closed_window_entries().any(|tab| tab.id == id)
    }

    pub(super) fn transfer_held_panes(&mut self, window: WindowId, scope: SessionScope) {
        for partial in held_panes(&mut self.undo, window) {
            partial.original.session = scope.id();
            self.blocks.place_held(CloseGroup::Panes(partial.id), scope);
        }
    }

    pub(super) fn rename_held_panes(&mut self, window: WindowId) {
        let tab = self.directory.window(window).expect("renamed window");
        for partial in held_panes(&mut self.undo, window) {
            partial.original.layout.name.clone_from(&tab.layout.name);
            partial.original.layout.automatic_name = tab.layout.automatic_name;
        }
    }

    pub(super) fn replace_held_neighbor(
        &mut self,
        window: WindowId,
        outgoing: BlockId,
        incoming: BlockId,
    ) {
        for partial in held_panes(&mut self.undo, window) {
            partial.replace_neighbor(outgoing, incoming);
        }
    }
}

fn held_panes(undo: &mut [UndoEntry], window: WindowId) -> impl Iterator<Item = &mut ClosedPanes> {
    undo.iter_mut()
        .filter_map(move |entry| match &mut entry.change {
            UndoClose::Panes(partial) if partial.original.id == window => Some(partial),
            _ => None,
        })
}

impl Sessions {
    pub(crate) fn closed_sessions_for(&self, owner: UndoOwner) -> Vec<ClosedSession> {
        let now = Instant::now();
        self.read()
            .undo
            .iter()
            .filter(|entry| entry.owner == owner && entry.expires > now)
            .filter_map(|entry| match &entry.change {
                UndoClose::Session(selection, session) => Some(ClosedSession {
                    session: session.view().clone(),
                    selection: *selection,
                }),
                _ => None,
            })
            .collect()
    }

    pub(super) fn reap_closed_windows(&self) {
        let _result = self.transact(|edit, _| {
            edit.expire_undo();
            Ok(())
        });
    }
}

impl Workspace {
    pub(super) fn close_session(&mut self, selection: SessionClose) -> Result<ClosedGroup> {
        let session = self.directory.remove_session(selection.id)?;
        let blocks = self
            .blocks
            .listed()
            .filter(|pane| pane.scope.id() == Some(selection.id))
            .map(|pane| pane.binding.process.block)
            .collect();
        Ok(ClosedGroup {
            change: UndoClose::Session(selection, session),
            blocks,
        })
    }

    pub(super) fn remember_close_order(&mut self) {
        self.directory.remember_order(
            self.undo
                .iter()
                .filter_map(|entry| Some(entry.change.session()?.id)),
            self.undo
                .iter()
                .flat_map(|entry| entry.change.reserved())
                .map(|window| window.id),
        );
    }

    pub(super) fn undo_deadline(
        &self,
        owner: UndoOwner,
        close: CloseId,
        version: CatalogVersion,
    ) -> Option<Instant> {
        let entry = self.undo.iter().find(|entry| {
            entry.owner == owner && entry.version == version && entry.reservation().id() == close
        })?;
        (entry.expires > Instant::now()).then_some(entry.expires)
    }

    pub(super) fn next_undo_deadline(&self) -> Option<Instant> {
        self.undo.iter().map(|item| item.expires).min()
    }

    pub(super) fn expire_undo(&mut self, now: Instant) -> Vec<Arc<TerminalProcess>> {
        let expired: Vec<_> = self
            .undo
            .extract_if(.., |item| item.expires <= now)
            .collect();
        let mut shells = Vec::new();
        for item in expired {
            if let Some(session) = item.change.session() {
                self.release_services(Some(session.id));
            }
            for block in self.blocks.expire(item.change.group()) {
                let terminal = self.blocks.terminal(block).expect("expired terminal");
                shells.push(Arc::clone(&terminal.value));
            }
        }
        shells
    }
}
