//! Execute mutations on the host selected at admission and settle them in that view.

use super::close::{CloseEvent, GroupClose, UndoRequest};
use super::{CatalogEdit, Closed, MoveRequest, MoveTarget, SessionSave, UndoOffer, Workspace};
use crate::block::label::Rename;
use crate::host::{Host, ServerRun};
use crate::session::structure::{
    Handoff, ReadyEdit, Rejection, Reply as StructureReply, Resolution, WorkerEdit,
};
use crate::session::{SessionEdit, ViewId};
use crate::{PaneId, Result};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::{CatalogVersion, RestoreReceipt};
use kade_protocol::api::session::SessionView;
use kade_protocol::terminal::Geometry;
use kade_protocol::{BootId, ProcessRef, WindowId};
use std::ptr;
use std::sync::{Arc, Weak};
use std::time::Instant;

/// Who owns the next step after an edit leaves the queue.
#[must_use]
pub enum Dispatch {
    /// Run this mutation on a background thread.
    Worker(Work),
    /// The waiting viewer now owns the launch and its reply.
    Viewer,
    /// The request belongs to another view, host, or connection.
    Unclaimed(ReadyEdit),
}

/// A submitted mutation that owns its host and can run once on a worker.
#[must_use]
pub struct Work {
    host: Host,
    view: ViewId,
    lifetime: Weak<()>,
    run: Weak<ServerRun>,
    operation: Operation,
}

/// The result of one submitted mutation.
#[must_use]
pub struct Reply {
    view: ViewId,
    run: Option<Weak<ServerRun>>,
    answer: Answer,
}

impl Reply {
    pub(crate) const fn placed(view: ViewId, reply: StructureReply) -> Self {
        Self {
            view,
            run: None,
            answer: Answer::Structure(reply),
        }
    }
}

enum Operation {
    Structure(WorkerEdit),
    Catalog(CatalogEdit),
    Move(MoveRequest),
    Rename(Rename),
    Save(SessionEdit),
    Close(GroupClose),
    Undo(Arc<UndoRequest>),
}

enum Answer {
    Canceled,
    Structure(StructureReply),
    Catalog(CatalogEdit, Result<()>),
    Move(MoveRequest, Result<CatalogVersion>),
    Rename(Host, Rename, Result<CatalogVersion>),
    Save(SessionEdit, Result<SessionView>),
    Close(BootId, Result<CloseEvent>),
    Undo(Arc<UndoRequest>, Result<RestoreReceipt>),
}

/// A checked result for the originating view.
pub enum Finished {
    /// Apply presentation changes and any ready turn.
    Structure(Resolution),
    /// A catalog edit failed or completed.
    Catalog(Result<()>),
    /// The host acknowledged or rejected a move. The catalog controls focus.
    MoveReply(Result<CatalogVersion>),
    /// A confirmed label change and the next queued edit.
    Renamed {
        /// Whether the reply changed the saved label.
        result: Result<bool>,
        /// A label edit queued behind the confirmed edit.
        next: Option<Work>,
    },
    /// A pending session save completed.
    SessionSaved(Result<SessionView>),
    /// A close completed and may have added an Undo entry.
    Closed(Result<Closed>),
    /// An Undo request completed.
    Undone(Result<()>),
}

impl Work {
    /// Wait for any reserved input turn and send the mutation once.
    pub fn run(self) -> Reply {
        let Self {
            host,
            view,
            lifetime,
            run,
            operation,
        } = self;
        let answer = if lifetime.strong_count() == 0 || run.strong_count() == 0 {
            Answer::Canceled
        } else {
            match operation {
                Operation::Structure(dispatch) => Answer::Structure(dispatch.execute(&host)),
                Operation::Catalog(edit) => {
                    let result = host.edit_catalog(&edit);
                    Answer::Catalog(edit, result)
                }
                Operation::Move(move_) => {
                    let result = host.move_pane(&move_);
                    Answer::Move(move_, result)
                }
                Operation::Rename(rename) => {
                    let result = host.rename_pane(&rename);
                    Answer::Rename(host, rename, result)
                }
                Operation::Save(save) => {
                    let result = host.save_session(&save);
                    Answer::Save(save, result)
                }
                Operation::Close(close) => {
                    let (epoch, result) = close.execute(&host);
                    Answer::Close(epoch, result)
                }
                Operation::Undo(undo) => {
                    let result = host.undo(&undo);
                    Answer::Undo(undo, result)
                }
            }
        };
        Reply {
            view,
            run: Some(run),
            answer,
        }
    }
}

impl Workspace {
    pub(super) fn check_host_binding(&self, selected: &Host) -> Result<(), Rejection> {
        let run = &self.workspace().ok_or(Rejection::Disconnected)?.run;
        if run
            .client
            .get()
            .is_some_and(|client| *client != selected.client_id())
        {
            return Err(Rejection::HostChanged);
        }
        Ok(())
    }

    pub(super) fn work_host(&self, selected: &Host) -> Result<Host, Rejection> {
        self.check_host_binding(selected)?;
        Ok(selected.clone())
    }

    fn work(&self, host: Host, operation: Operation) -> Work {
        Work {
            host,
            view: self.viewport.id,
            lifetime: Arc::downgrade(&self.work_lifetime),
            run: self.run.as_ref().map_or_else(Weak::new, Arc::downgrade),
            operation,
        }
    }

    /// Start the ready structure turn or pass it to its terminal viewer.
    pub fn dispatch_structure(
        &self,
        host: &Host,
        ready: ReadyEdit,
        grid: impl FnOnce(PaneId) -> Geometry,
        anchor: impl FnOnce(PaneId) -> Option<ProcessRef>,
    ) -> Dispatch {
        let request = ready.request();
        let Ok(host) = self.work_host(host) else {
            return Dispatch::Unclaimed(ready);
        };
        if !self
            .edits
            .writes
            .in_flight(request.tab())
            .is_some_and(|current| current.matches(request))
        {
            return Dispatch::Unclaimed(ready);
        }
        match ready.dispatch(&host, grid, anchor) {
            Handoff::Viewer => Dispatch::Viewer,
            Handoff::Worker(edit) => Dispatch::Worker(self.work(host, Operation::Structure(edit))),
        }
    }

    /// Reserve one session save for the view.
    ///
    /// # Errors
    /// Reject the same requests as [`Self::check_session_save`].
    pub fn save_session_work(&mut self, host: &Host, save: SessionSave) -> Result<Work, Rejection> {
        self.check_host_binding(host)?;
        let edit = self.begin_session_save(save)?;
        Ok(self.work(host.clone(), Operation::Save(edit)))
    }

    /// Bind the catalog edit to the selected host.
    ///
    /// # Errors
    /// Reject a workspace from another host.
    pub fn catalog_work(&self, host: &Host, edit: CatalogEdit) -> Result<Work, Rejection> {
        if edit.view != self.viewport.id {
            return Err(Rejection::TabChanged);
        }
        Ok(self.work(self.work_host(host)?, Operation::Catalog(edit)))
    }

    /// Admit a move and bind its worker to the selected host.
    ///
    /// # Errors
    /// Reject a stale source or destination, or a pending move.
    pub fn move_work(
        &mut self,
        host: &Host,
        from: WindowId,
        pane: &TerminalBinding,
        target: MoveTarget,
    ) -> Result<Work, Rejection> {
        let host = self.work_host(host)?;
        let request = self.begin_move(from, pane, target)?;
        Ok(self.work(host, Operation::Move(request)))
    }

    /// Propose a label for the live process.
    ///
    /// # Errors
    /// Reject a disconnected workspace or a replaced process.
    pub fn rename_block(
        &mut self,
        host: &Host,
        process: ProcessRef,
        label: Option<String>,
    ) -> Result<Option<Work>, Rejection> {
        let host = self.work_host(host)?;
        Ok(self
            .propose_label(process, label)?
            .map(|request| self.work(host, Operation::Rename(request))))
    }

    #[cfg(feature = "simulation")]
    /// Settle a simulated host reply with the shared label tracker.
    pub fn simulate_rename(
        &mut self,
        host: &Host,
        request: &Rename,
        result: Result<CatalogVersion>,
    ) -> Option<Finished> {
        self.finish_rename(host.clone(), request, result)
    }

    fn finish_rename(
        &mut self,
        host: Host,
        request: &Rename,
        result: Result<CatalogVersion>,
    ) -> Option<Finished> {
        let done = self.settle_label(request, result)?;
        Some(Finished::Renamed {
            result: done.changed,
            next: done
                .next
                .map(|request| self.work(host, Operation::Rename(request))),
        })
    }

    /// Bind a close and its input turn to the selected host.
    ///
    /// # Errors
    /// Reject a workspace from another host.
    pub fn close_work(&self, host: &Host, request: GroupClose) -> Result<Work, Rejection> {
        if request.view != self.viewport.id {
            return Err(Rejection::TabChanged);
        }
        Ok(self.work(self.work_host(host)?, Operation::Close(request)))
    }

    /// Reserve the displayed close only if it is still the next Undo on this host.
    #[must_use]
    pub fn undo_work(&self, host: &Host, offer: &UndoOffer, now: Instant) -> Option<Work> {
        let host = self.work_host(host).ok()?;
        let request = self.reserve_undo(Some(offer), now)?;
        Some(self.work(host, Operation::Undo(request)))
    }

    /// Apply a reply once. Ignore another view's replies and obsolete requests.
    pub fn finish(&mut self, reply: Reply, now: Instant) -> Option<Finished> {
        if reply.view != self.viewport.id
            || reply.run.as_ref().is_some_and(|run| {
                self.run
                    .as_ref()
                    .is_none_or(|current| !ptr::eq(run.as_ptr(), Arc::as_ptr(current)))
            })
        {
            return None;
        }
        Some(match reply.answer {
            Answer::Canceled => return None,
            Answer::Structure(reply) => Finished::Structure(self.complete(reply)?),
            Answer::Catalog(edit, result) => {
                if result.is_err() && !self.reject_catalog_edit(&edit) {
                    return None;
                }
                Finished::Catalog(result)
            }
            Answer::Move(request, result) => {
                Finished::MoveReply(self.complete_move(&request, result)?)
            }
            Answer::Rename(host, request, result) => {
                return self.finish_rename(host, &request, result);
            }
            Answer::Save(request, result) => {
                if !self.finish_session_save(&request) {
                    return None;
                }
                Finished::SessionSaved(result)
            }
            Answer::Close(epoch, result) => {
                Finished::Closed(self.complete_close(epoch, result, now)?)
            }
            Answer::Undo(request, result) => {
                Finished::Undone(self.complete_undo(&request, result, now)?)
            }
        })
    }
}
