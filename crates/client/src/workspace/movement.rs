//! Admit a move against a live catalog and follow the exact process after placement.

use super::{Subscription, Workspace};
use crate::api::request_id;
use crate::host::{Host, HostSnapshot};
use crate::session::structure::Rejection;
use crate::{Error, Result};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::api::window::{MoveDestination, MoveFocus, MoveSource, MoveSplit, WindowView};
use kade_protocol::{BootId, ProcessRef, RequestId, WindowId};
use std::sync::Arc;

/// A new tab or a split in an existing tab.
#[derive(Clone, Copy)]
pub enum MoveTarget {
    /// Keep the process running in a new tab.
    NewTab,
    /// Split a pane in this tab or another tab in the session.
    Tab(MoveSplit),
}

/// A move pinned to the admitting host run and source process.
#[derive(Clone)]
pub struct MoveRequest(Arc<Change>);

struct Change {
    id: RequestId,
    process: ProcessRef,
    from: WindowId,
    to: MoveDestination,
}

impl MoveRequest {
    /// Destination reserved for this request.
    #[must_use]
    pub fn destination(&self) -> WindowId {
        self.0.to.id()
    }
}

/// One focus change confirmed by a live catalog.
pub struct MovedPane {
    /// The window that now owns the process.
    pub destination: WindowView,
    /// The same process that was selected at admission.
    pub process: ProcessRef,
}

#[derive(Default)]
pub(super) enum Movement {
    #[default]
    Idle,
    AwaitingReply(MoveRequest),
    AwaitingCatalog(MoveRequest, CatalogVersion),
    Placed(MoveRequest),
}

impl Movement {
    pub(super) fn exited(&mut self, process: ProcessRef) {
        match self {
            Self::AwaitingReply(request)
            | Self::AwaitingCatalog(request, _)
            | Self::Placed(request)
                if request.0.process == process
                    || request.0.to.anchors().any(|target| target == process) =>
            {
                *self = Self::Idle;
            }
            _ => (),
        }
    }

    pub(super) fn observe(&mut self, workspace: &HostSnapshot) {
        let (request, waiting) = match self {
            Self::Idle => return,
            Self::AwaitingReply(request) => (request, true),
            Self::AwaitingCatalog(request, receipt) => {
                (request, !workspace.catalog.version.observes(receipt))
            }
            Self::Placed(request) => (request, false),
        };
        let change = request.0.as_ref();
        let live = |process: ProcessRef| {
            workspace.catalog.version.epoch == process.boot
                && workspace
                    .block(process.block)
                    .is_some_and(|b| b.process == process)
        };
        let Some((owner, _)) = workspace
            .owner(change.process.block)
            .filter(|_| live(change.process) && change.to.anchors().all(live))
        else {
            *self = Self::Idle;
            return;
        };
        if owner.id == change.from && waiting {
            return;
        }
        *self = if change.to.matches(owner, change.process.block) {
            Self::Placed(request.clone())
        } else {
            Self::Idle
        };
    }
}

fn check_receipt(epoch: BootId, receipt: CatalogVersion) -> Result<CatalogVersion> {
    if receipt.epoch != epoch {
        return Err(Error::ReceiptRun);
    }
    Ok(receipt)
}

impl Workspace {
    /// The destination while the host is confirming this move.
    #[must_use]
    pub fn move_destination(&self) -> Option<WindowId> {
        match &self.movement {
            Movement::AwaitingReply(request) | Movement::AwaitingCatalog(request, _) => {
                Some(request.destination())
            }
            Movement::Idle | Movement::Placed(_) => None,
        }
    }

    /// Check the live owner, process and target before reserving the single move in this view.
    ///
    /// # Errors
    /// Reject a cached catalog, another pending move or a stale source or destination.
    pub fn begin_move(
        &mut self,
        from: WindowId,
        pane: &TerminalBinding,
        target: MoveTarget,
    ) -> Result<MoveRequest, Rejection> {
        self.live().ok_or(Rejection::Disconnected)?;
        if self.move_destination().is_some() {
            return Err(Rejection::Full);
        }
        let to = self.editor(from, None)?.move_destination(pane, target)?;
        let request = MoveRequest(Arc::new(Change {
            id: request_id(),
            process: pane.process,
            from,
            to,
        }));
        self.movement = Movement::AwaitingReply(request.clone());
        Ok(request)
    }

    /// Record a receipt for the current request. A reply never grants focus.
    /// Return `None` for an obsolete request or another view's reply.
    ///
    /// # Errors
    /// Report a refusal or a receipt from another host run.
    pub fn complete_move(
        &mut self,
        request: &MoveRequest,
        result: Result<CatalogVersion>,
    ) -> Option<Result<CatalogVersion>> {
        let Movement::AwaitingReply(current) = &self.movement else {
            return None;
        };
        if !Arc::ptr_eq(&current.0, &request.0) {
            return None;
        }

        let receipt = result.and_then(|version| check_receipt(request.0.process.boot, version));
        if let Ok(version) = receipt {
            self.movement = Movement::AwaitingCatalog(request.clone(), version);
            if let Subscription::Live(workspace) = &self.subscription {
                self.movement.observe(workspace);
            }
        } else {
            self.movement = Movement::Idle;
        }
        Some(receipt)
    }

    /// Take the catalog-confirmed focus change once. A view can ignore it.
    pub fn take_moved_pane(&mut self) -> Option<MovedPane> {
        self.live()?;
        let Movement::Placed(request) = &self.movement else {
            return None;
        };
        let moved = MovedPane {
            destination: self.tab(request.destination())?.clone(),
            process: request.0.process,
        };
        self.movement = Movement::Idle;
        Some(moved)
    }
}

impl Host {
    /// Send the move on the host run that owns the process.
    ///
    /// # Errors
    /// Refuse a changed host run or a reply for another process or tab.
    pub fn move_pane(&self, request: &MoveRequest) -> Result<CatalogVersion> {
        let change = request.0.as_ref();
        let command = ApiRequest::Block(BlockRequest::Move {
            focus: MoveFocus::Follow,
            request_id: change.id,
            pane: change.process,
            from: MoveSource::Window(change.from),
            to: change.to,
        });
        self.workspace_request_in_epoch(&command, Some(change.process.boot))?
            .moved()
    }
}

#[cfg(test)]
mod tests {
    use super::{CatalogVersion, check_receipt};

    #[test]
    fn lean_move_receipts() -> anyhow::Result<()> {
        for line in include_str!("../../tests/fixtures/move-receipts.tsv").lines() {
            let [issuer, committed, live, seen, accepted, visible]: [&str; 6] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let revision = committed.parse()?;
            let receipt = (issuer != "-").then(|| CatalogVersion {
                epoch: super::BootId(issuer.parse().unwrap()),
                revision,
            });
            let catalog = CatalogVersion {
                epoch: super::BootId(live.parse()?),
                revision: seen.parse()?,
            };
            assert_eq!(
                receipt.is_some_and(|receipt| check_receipt(catalog.epoch, receipt).is_ok()),
                accepted.parse::<bool>()?,
                "{line}"
            );
            assert_eq!(
                receipt.is_some_and(|receipt| catalog.observes(&receipt)),
                visible.parse::<bool>()?,
                "{line}"
            );
        }
        Ok(())
    }
}
