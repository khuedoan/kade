//! Restore a close in the caller's history after the complete workspace is saved.

use super::{CloseTarget, Sessions, UndoClose, UndoOwner, UndoReservation, Workspace};
use crate::session::focus;
use crate::session::store::WriterState;
use crate::{Error, Result};
use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::session::{ResolvedClose, SessionView, UndoSelector};
use kade_protocol::api::window::WindowView;
use kade_session::{BlockId, SessionScope, WindowId};
use std::collections::BTreeMap;
use std::slice::from_ref;
use std::time::Instant;

impl UndoClose {
    fn closed_window(&self, id: WindowId) -> bool {
        matches!(self, Self::Windows(_, windows) if windows.iter().any(|window| window.id == id))
    }
}

impl Sessions {
    pub(crate) fn resolve_undo(
        &self,
        owner: UndoOwner,
        selector: UndoSelector,
    ) -> Result<ResolvedClose> {
        let window = match selector {
            UndoSelector::Latest => None,
            UndoSelector::Window(id) => Some(id),
        };
        let state = self.read();
        let now = Instant::now();
        let entry = state
            .undo
            .iter()
            .rfind(|entry| {
                entry.owner == owner
                    && entry.expires > now
                    && window.is_none_or(|id| entry.change.closed_window(id))
            })
            .ok_or_else(|| match selector {
                UndoSelector::Latest => Error::Stale("No recent close for this client"),
                UndoSelector::Window(_) => Error::Expired("window"),
            })?;
        Ok(ResolvedClose {
            version: entry.version,
            window,
        })
    }

    pub(crate) fn undo_close(
        &self,
        owner: UndoOwner,
        target: CloseTarget,
    ) -> Result<RestoreReceipt> {
        let committed = self.transact(|edit, writer| {
            if let Some(receipt) = edit.state().replay_undo(owner, target)? {
                return Ok(receipt);
            }

            edit.restore_undo(writer, owner, target)
        })?;
        let mut receipt = committed.value;
        if let CloseTarget::Resolved(ResolvedClose {
            window: Some(id), ..
        }) = target
        {
            receipt.windows.retain(|window| window.id == id);
        }
        Ok(receipt)
    }
}

pub(in crate::session) struct Restored {
    pub(in crate::session) reservation: UndoReservation,
    pub(in crate::session) windows: Vec<WindowView>,
    pub(in crate::session) terminals: Vec<BlockId>,
    pub(in crate::session) session: Option<SessionView>,
}

impl Workspace {
    pub(in crate::session) fn restore_undo(
        &mut self,
        writer: &WriterState,
        owner: UndoOwner,
        target: CloseTarget,
    ) -> Result<Restored> {
        let index = self.undo_index(owner, target)?;
        let change = &self.undo[index].change;
        if change.session().is_none() {
            let mut added = BTreeMap::new();
            for tab in change.reserved() {
                self.check_session(tab.session)?;
                if self.directory.window(tab.id).is_none() {
                    *added.entry(SessionScope::from(tab.session)).or_insert(0) += 1;
                }
            }
            for (scope, count) in added {
                writer.check_tab_scope(self, scope, count)?;
            }
        }
        let terminals = self.blocks.restore(change.group());
        let mut windows = self.directory.to_vec();
        let returning = if let UndoClose::Panes(partial) = change {
            partial.restore(self, &mut windows, &terminals)?;
            from_ref(&partial.original)
        } else {
            for tab in change.windows() {
                let position = self.directory.restore_window_index(tab.id, &windows);
                windows.insert(position, tab.clone());
            }
            change.windows()
        };
        for active in returning.iter().filter(|window| window.focus.is_active) {
            focus::activate(&mut windows, active.session, active.id);
        }
        if let UndoClose::Session(_, session) = change {
            self.directory.restore_session(session.clone(), windows);
        } else {
            self.directory.replace_windows(windows);
        }
        let restored = self
            .directory
            .windows()
            .filter(|window| returning.iter().any(|entry| entry.id == window.id))
            .cloned()
            .collect();

        let entry = self.undo.remove(index);
        Ok(Restored {
            reservation: entry.reservation(),
            windows: restored,
            terminals,
            session: entry.change.session().cloned(),
        })
    }

    fn undo_index(&self, owner: UndoOwner, target: CloseTarget) -> Result<usize> {
        let now = Instant::now();
        self.undo
            .iter()
            .position(|entry| {
                entry.owner == owner
                    && entry.expires > now
                    && entry.reservation().matches(target)
                    && !matches!(target, CloseTarget::Resolved(ResolvedClose { window: Some(id), .. })
                        if !entry.change.closed_window(id))
            })
            .ok_or_else(|| super::expired(target))
    }
}
