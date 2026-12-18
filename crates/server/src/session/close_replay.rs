//! Replay selection edits within one host run.

use super::undo::{ClosedGroup, UndoClose, UndoEntry, UndoOwner, UndoReservation, expired};
use super::{Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::api::catalog::{CatalogVersion, CloseReceipt, RestoreReceipt};
use kade_protocol::api::session::{CloseTarget, ResolvedClose, SessionClose, SessionCloseGuard};
use kade_protocol::api::window::WindowCloseGuard;
use kade_protocol::{BlockId, CloseId, ProcessRef, SessionId, WindowId};
use std::collections::{BTreeSet, VecDeque};
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CAPACITY: usize = 128;

#[derive(PartialEq, Eq)]
enum Selection {
    Session {
        id: SessionId,
        guard: SessionCloseGuard,
    },
    Windows {
        ids: Vec<WindowId>,
        guard: WindowCloseGuard,
    },
    Panes {
        source: WindowId,
        terminals: Vec<ProcessRef>,
    },
}

impl Selection {
    fn check_guard(&self, state: &Workspace, at: CatalogVersion) -> Result<()> {
        match self {
            Self::Session { id, guard } => {
                if state.version != at && !state.directory.can_close_session(*id, *guard, at) {
                    return Err(Error::Stale("Close catalog version is out of date"));
                }
            }
            Self::Windows {
                guard: WindowCloseGuard::Catalog,
                ..
            } => {
                if state.version != at {
                    return Err(Error::Stale("Close catalog version is out of date"));
                }
            }
            Self::Windows {
                ids,
                guard: WindowCloseGuard::Contents(tabs),
            } => {
                if !ids.iter().eq(tabs.keys()) {
                    return Err(Error::Invalid("reviewed tab selection"));
                }
                for (&id, contents) in tabs {
                    let window = state.directory.window(id).ok_or(Error::Missing("window"))?;
                    if !contents.matches(window, |process| state.blocks.resolve(process).is_some())
                    {
                        return Err(Error::Stale(
                            "The selected tabs changed. Review them again.",
                        ));
                    }
                }
            }
            Self::Windows {
                guard: WindowCloseGuard::Selection,
                ..
            }
            | Self::Panes { .. } => {}
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct CloseAttempt {
    owner: UndoOwner,
    id: CloseId,
    at: CatalogVersion,
    selection: Selection,
}

impl CloseAttempt {
    pub(crate) const fn session(
        owner: UndoOwner,
        selection: SessionClose,
        guard: SessionCloseGuard,
    ) -> Self {
        Self {
            owner,
            id: selection.close,
            at: selection.at,
            selection: Selection::Session {
                id: selection.id,
                guard,
            },
        }
    }

    pub(crate) fn windows(
        owner: UndoOwner,
        id: CloseId,
        at: CatalogVersion,
        mut ids: Vec<WindowId>,
        guard: WindowCloseGuard,
    ) -> Self {
        ids.sort_unstable();
        Self {
            owner,
            id,
            at,
            selection: Selection::Windows { ids, guard },
        }
    }

    pub(crate) fn panes(
        owner: UndoOwner,
        id: CloseId,
        at: CatalogVersion,
        source: WindowId,
        mut terminals: Vec<ProcessRef>,
    ) -> Self {
        terminals.sort_unstable_by_key(|target| (target.block, target.boot, target.process));
        Self {
            owner,
            id,
            at,
            selection: Selection::Panes { source, terminals },
        }
    }

    pub(super) fn replay(&self, state: &Workspace) -> Result<Option<CatalogVersion>> {
        if let Some(version) = state.close_replay.lookup(self, state.version)? {
            return Ok(Some(version));
        }
        if state
            .undo
            .iter()
            .any(|entry| entry.reservation().id() == self.id)
        {
            return Err(Error::CloseConflict);
        }
        self.selection.check_guard(state, self.at)?;
        Ok(None)
    }

    pub(super) fn hold(&self, state: &mut Workspace) -> Result<ClosedGroup> {
        state.remember_close_order();
        let group = match &self.selection {
            Selection::Session { id, .. } => state.close_session(SessionClose {
                id: *id,
                close: self.id,
                at: self.at,
            }),
            Selection::Windows { ids, .. } => state.close_windows(ids, self.id),
            Selection::Panes { source, terminals } => {
                state.close_panes(*source, terminals, self.id)
            }
        }?;
        state
            .blocks
            .hold(group.change.group(), &group.blocks)
            .map_err(|_| Error::Stale("Pane is already closed"))?;
        Ok(group)
    }
}

pub(super) struct PendingClose {
    pub(super) attempt: CloseAttempt,
    pub(super) change: UndoClose,
}

impl PendingClose {
    pub(super) fn commit(self, state: &mut Workspace) {
        state.undo.push(UndoEntry::new(
            self.attempt.owner,
            self.change,
            state.version,
            Duration::from_secs(state.settings.undo_seconds.into()),
        ));
        Arc::make_mut(&mut state.close_replay).record_close(self.attempt, state.version);
    }
}

struct CloseRecord {
    attempt: CloseAttempt,
    version: CatalogVersion,
}

struct UndoRecord {
    owner: UndoOwner,
    reservation: UndoReservation,
    receipt: RestoreReceipt,
}

#[derive(Clone, Default)]
pub(super) struct CloseReplay {
    floor: u64,
    closes: VecDeque<Arc<CloseRecord>>,
    restores: VecDeque<Arc<UndoRecord>>,
}

impl CloseReplay {
    fn record(&self, close: CloseId) -> Option<&CloseRecord> {
        self.closes
            .iter()
            .find_map(|record| (record.attempt.id == close).then_some(record.as_ref()))
    }

    fn lookup(
        &self,
        attempt: &CloseAttempt,
        now: CatalogVersion,
    ) -> Result<Option<CatalogVersion>> {
        if let Some(record) = self.record(attempt.id) {
            return if &record.attempt == attempt {
                Ok(Some(record.version))
            } else {
                Err(Error::CloseConflict)
            };
        }

        if !now.observes(&attempt.at) || attempt.at.revision < self.floor {
            return Err(Error::Stale("Close catalog version is out of date"));
        }
        if self
            .restores
            .iter()
            .any(|record| record.reservation.id() == attempt.id)
        {
            return Err(Error::CloseConflict);
        }
        Ok(None)
    }

    fn record_close(&mut self, attempt: CloseAttempt, version: CatalogVersion) {
        if self.closes.len() == CAPACITY {
            self.floor = self
                .closes
                .pop_front()
                .expect("full close history")
                .version
                .revision;
        }
        self.closes
            .push_back(Arc::new(CloseRecord { attempt, version }));
    }

    fn record_undo(&mut self, record: UndoRecord) {
        if self.restores.len() == CAPACITY {
            self.restores.pop_front();
        }
        self.restores.push_back(Arc::new(record));
    }

    pub(super) fn invalidate(&mut self, hidden: &BTreeSet<BlockId>, session: Option<SessionId>) {
        self.restores.retain(|record| {
            record
                .reservation
                .session()
                .is_none_or(|id| Some(id) != session)
                && !record.receipt.windows.iter().any(|window| {
                    window
                        .layout
                        .blocks
                        .iter()
                        .any(|block| hidden.contains(block))
                })
        });
    }
}

impl Sessions {
    pub(crate) fn close_selection(&self, attempt: CloseAttempt) -> Result<CloseReceipt> {
        let started = Instant::now();
        let close = attempt.id;
        let owner = attempt.owner;
        let committed = self.transact(|edit, _| {
            let replay = edit.close(attempt)?;
            Ok((replay, edit.state().settings.undo_seconds == 0))
        })?;
        let (replay, immediate) = committed.value;
        let version = replay.unwrap_or(committed.version);
        if replay.is_none() && immediate {
            self.reap_closed_windows();
        }

        let undo_before_ms = self
            .read()
            .undo_deadline(owner, close, version)
            .and_then(|end| {
                let millis = end.duration_since(started).as_millis();
                NonZeroU64::new(u64::try_from(millis).ok()?)
            });
        Ok(CloseReceipt {
            close,
            version,
            undo_before_ms,
        })
    }
}

impl Workspace {
    pub(super) fn replay_undo(
        &self,
        owner: UndoOwner,
        target: CloseTarget,
    ) -> Result<Option<RestoreReceipt>> {
        let Some(record) = self
            .close_replay
            .restores
            .iter()
            .find(|record| record.owner == owner && record.reservation.matches(target))
        else {
            return Ok(None);
        };
        if record
            .reservation
            .session()
            .is_some_and(|id| self.directory.session(id).is_none())
            || matches!(target, CloseTarget::Resolved(ResolvedClose { window: Some(id), .. })
                if !record.receipt.windows.iter().any(|window| window.id == id))
            || !record.receipt.windows.iter().all(|restored| {
                self.directory.window(restored.id).is_some_and(|current| {
                    current.session == restored.session
                        && restored
                            .layout
                            .blocks
                            .iter()
                            .all(|block| current.layout.blocks.contains(block))
                })
            })
        {
            return Err(expired(target));
        }
        Ok(Some(record.receipt.clone()))
    }

    pub(super) fn remember_undo(
        &mut self,
        owner: UndoOwner,
        reservation: UndoReservation,
        receipt: &RestoreReceipt,
    ) {
        Arc::make_mut(&mut self.close_replay).record_undo(UndoRecord {
            owner,
            reservation,
            receipt: receipt.clone(),
        });
    }
}
