//! A close reply and its catalog change can arrive in either order.

use super::close::{CloseEvent, UndoRequest, UndoTarget};
use super::{Restored, Workspace};
use crate::host::HostSnapshot;
use crate::terminal::{Restore, ScreenStatus, screen};
use crate::{Error, Result};
use kade_protocol::api::catalog::{CatalogVersion, RestoreReceipt};
use kade_protocol::{BlockId, BootId, CloseId, ProcessRef, SessionId, WindowId};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// The changes a view needs after a successful close.
pub struct Closed {
    /// Time until the view should refresh its Undo action.
    pub expires_in: Option<Duration>,
}

/// The exact reservation shown by an Undo button.
#[derive(Clone)]
pub struct UndoOffer {
    /// Name of the closed selection.
    pub name: Arc<str>,
    /// Local reply time for ordering offers from different hosts.
    pub received: Instant,
    close: CloseId,
}

#[derive(Default)]
pub(crate) struct History {
    items: Vec<Item>,
    pending: Option<(Weak<UndoRequest>, Item)>,
    latest: Weak<HostSnapshot>,
}

struct Item {
    target: UndoTarget,
    name: Arc<str>,
    received: Instant,
    version: CatalogVersion,
    expires: Instant,
    confirmed: bool,
}

impl Item {
    fn observe(&mut self, workspace: &HostSnapshot) -> bool {
        if !workspace.catalog.version.observes(&self.version) {
            return true;
        }
        self.confirmed = true;
        match &self.target {
            UndoTarget::Session { selection, .. } => workspace
                .catalog
                .sessions
                .iter()
                .all(|session| session.id != selection.id),
            UndoTarget::Tabs { focus, .. } => {
                focus.iter().all(|(id, _)| workspace.tab(*id).is_none())
            }
            UndoTarget::Panes { panes, .. } => {
                panes.iter().all(|&block| workspace.block(block).is_none())
            }
        }
    }
}

impl History {
    pub(super) fn observe(&mut self, workspace: &Arc<HostSnapshot>, now: Instant) {
        if let Some(previous) = self.latest.upgrade()
            && previous
                .catalog
                .version
                .observes(&workspace.catalog.version)
        {
            return;
        }
        self.latest = Arc::downgrade(workspace);
        self.prune(workspace, now);
    }

    fn prune(&mut self, workspace: &HostSnapshot, now: Instant) {
        self.items
            .retain_mut(|item| item.expires > now && item.observe(workspace));
    }

    fn insert(&mut self, mut item: Item, workspace: &HostSnapshot, now: Instant) -> bool {
        let latest = self.latest.upgrade();
        let workspace = latest.as_deref().unwrap_or(workspace);
        self.prune(workspace, now);
        if item.expires <= now || !item.observe(workspace) {
            return false;
        }
        let index = self
            .items
            .partition_point(|other| other.version.revision <= item.version.revision);
        self.items.insert(index, item);
        true
    }

    fn next(&mut self, workspace: &HostSnapshot, now: Instant) -> Option<usize> {
        if let Some((owner, _)) = &self.pending {
            if owner.strong_count() != 0 {
                return None;
            }
            let (_, abandoned) = self.pending.take()?;
            self.insert(abandoned, workspace, now);
        }
        self.items
            .iter()
            .rposition(|item| item.confirmed && item.expires > now)
    }
}

impl Workspace {
    /// Do not replay queued input until the host confirms the restored process
    /// in this exact window. The previous revision can already contain the window.
    pub fn restore<'a>(
        &self,
        window: WindowId,
        scope: Option<SessionId>,
        process: Option<ProcessRef>,
        same_focus: bool,
        screens: impl ExactSizeIterator<Item = Option<&'a ScreenStatus>>,
    ) -> Restore {
        if process.is_some_and(|target| {
            self.live_epoch() != Some(target.boot)
                || self.exited.contains(&target)
                || self
                    .live_block(target.block)
                    .is_some_and(|b| b.process != target)
        }) {
            return Restore::Cancel;
        }
        let owner = process
            .filter(|p| self.live_block(p.block).is_some_and(|b| b.process == *p))
            .and_then(|p| self.owner(p.block));
        let same_window =
            owner.is_none_or(|w| w.id == window && scope.is_none_or(|id| w.session == Some(id)));
        screen::restore(same_focus && same_window, owner.is_some(), screens)
    }

    /// Ignore replies from previous host runs. A close can arrive while offline.
    #[must_use]
    pub fn complete_close(
        &self,
        epoch: BootId,
        result: Result<CloseEvent>,
        now: Instant,
    ) -> Option<Result<Closed>> {
        let workspace = self.subscription.workspace()?;
        if epoch != workspace.catalog.version.epoch {
            return None;
        }
        let run = self.run.as_ref()?;
        Some(result.and_then(|event| {
            let CloseEvent {
                target,
                name,
                version,
                expires,
            } = event;
            if version.epoch != epoch {
                return Err(Error::ReceiptRun);
            }
            let expires_in = expires.and_then(|expires| {
                let inserted = run.history().insert(
                    Item {
                        target,
                        name: name.into(),
                        received: now,
                        version,
                        expires,
                        confirmed: false,
                    },
                    workspace,
                    now,
                );
                inserted.then(|| expires.duration_since(now))
            });
            Ok(Closed { expires_in })
        }))
    }

    /// Name of the latest confirmed close that can still be restored.
    #[must_use]
    pub fn undo_label(&self, now: Instant) -> Option<Arc<str>> {
        self.undo_offer(now).map(|offer| offer.name)
    }

    /// The latest confirmed close in this host's revision order.
    #[must_use]
    pub fn undo_offer(&self, now: Instant) -> Option<UndoOffer> {
        self.live()?;
        if self.restored.is_some() {
            return None;
        }
        let mut history = self.run.as_ref()?.history();
        let index = history.next(self.workspace()?, now)?;
        let item = &history.items[index];
        let offer = UndoOffer {
            name: Arc::clone(&item.name),
            received: item.received,
            close: item.target.id(),
        };
        drop(history);
        Some(offer)
    }

    /// Admit one restore across every view of the host. Return this request with its reply.
    #[must_use]
    pub fn begin_undo(&self, now: Instant) -> Option<Arc<UndoRequest>> {
        self.reserve_undo(None, now)
    }

    pub(super) fn reserve_undo(
        &self,
        offer: Option<&UndoOffer>,
        now: Instant,
    ) -> Option<Arc<UndoRequest>> {
        if self.restored.is_some() {
            return None;
        }
        let epoch = self.live()?.version.epoch;
        let mut history = self.run.as_ref()?.history();
        let index = history.next(self.workspace()?, now)?;
        if offer.is_some_and(|offer| offer.close != history.items[index].target.id()) {
            return None;
        }
        let item = history.items.remove(index);
        let request = Arc::new(UndoRequest {
            epoch,
            target: item.target.clone(),
        });
        history.pending = Some((Arc::downgrade(&request), item));
        drop(history);
        Some(request)
    }

    /// Restore a failed attempt to its original position while the host still reserves it.
    #[must_use]
    pub fn complete_undo(
        &mut self,
        request: &Arc<UndoRequest>,
        result: Result<RestoreReceipt>,
        now: Instant,
    ) -> Option<Result<()>> {
        let workspace = self.subscription.workspace()?;
        let mut history = self.run.as_ref()?.history();
        let (_, item) = history
            .pending
            .take_if(|(active, _)| active.ptr_eq(&Arc::downgrade(request)))?;
        if result.is_err() {
            history.insert(item, workspace, now);
        }
        drop(history);
        Some(result.map(|receipt| {
            if self.connected() {
                self.restored = Some(request.target.restored(receipt));
            }
        }))
    }

    /// The host focuses a restored block before or after it replies to Undo.
    #[must_use]
    pub fn restores(&self, block: BlockId) -> bool {
        if let Some(restored) = &self.restored {
            return restored
                .windows
                .iter()
                .any(|(_, focus)| *focus == Some(block));
        }
        self.run.as_ref().is_some_and(|run| {
            run.history()
                .pending
                .as_ref()
                .is_some_and(|(_, item)| item.target.pane() == Some(block))
        })
    }

    /// Consume the restored selection after observing the commit. The host may
    /// coalesce the restore and a later move or close into a single snapshot.
    ///
    /// # Errors
    /// Discard the selection when its session or block ownership changed.
    #[must_use]
    pub fn take_restored(&mut self) -> Option<Result<Restored>> {
        if !self
            .live()?
            .version
            .observes(&self.restored.as_ref()?.version)
        {
            return None;
        }
        let mut restored = self.restored.take()?;
        if restored
            .session
            .is_some_and(|id| self.session_name(id).is_none())
        {
            return Some(Err(Error::RestoreSuperseded));
        }
        for (reply, focus) in &mut restored.windows {
            let Some(current) = self.tab(reply.id) else {
                return Some(Err(Error::RestoreSuperseded));
            };
            if current.session != reply.session
                || focus.is_some_and(|block| !reply.layout.blocks.contains(&block))
                || !reply.layout.blocks.iter().all(|&block| {
                    self.live_block(block).is_some() && current.layout.blocks.contains(&block)
                })
            {
                return Some(Err(Error::RestoreSuperseded));
            }
            reply.clone_from(current);
        }
        Some(Ok(restored))
    }

    /// Stop waiting for placement if the view changed while the request was in flight.
    pub fn discard_restore(&mut self) -> bool {
        self.restored.take().is_some()
    }
}
