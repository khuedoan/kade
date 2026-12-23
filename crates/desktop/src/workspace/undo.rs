//! A host can reply to Undo before either the catalog or the terminal screen arrives.

use crate::hosts::HostViewId;

use super::MAX_LOCAL_TABS;
use crate::window::Desktop;
use crate::window::input::{PendingEvent, PendingInput};
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::workspace::{Restored, UndoOffer};
use kade_client::{PaneId, Result};
use kade_protocol::{SessionId, WindowId};
use std::time::Instant;

pub(super) enum PendingUndo {
    Request {
        origin: Option<PaneId>,
        input: PendingInput,
    },
    Attaching {
        origin: Option<PaneId>,
        tab: WindowId,
        scope: Option<SessionId>,
        pane: PaneId,
        input: PendingInput,
    },
    Canceled,
}

#[derive(Clone)]
pub(crate) struct UndoNotice {
    pub(crate) owner: HostViewId,
    pub(crate) offer: UndoOffer,
    pub(crate) label: gpui::SharedString,
}

impl Desktop {
    pub(crate) fn undo_notice(&self, cx: &Context<Self>) -> Option<UndoNotice> {
        let (owner, offer) = self
            .host_views(cx)
            .filter_map(|(id, app)| Some((id, app.workspace.undo_offer()?)))
            .max_by_key(|(_, offer)| offer.received)?;
        let label = if owner == HostViewId::current(cx) {
            format!("Closed {}", offer.name)
        } else {
            format!("{} · Closed {}", self.host_label(owner, cx)?, offer.name)
        };
        Some(UndoNotice {
            owner,
            offer,
            label: label.into(),
        })
    }
}

impl WorkspaceView {
    pub(crate) const fn undo_holds_input(&self) -> bool {
        matches!(
            self.undo,
            Some(PendingUndo::Request { .. } | PendingUndo::Attaching { .. })
        )
    }

    pub(crate) fn undo_input_redirected(&self) -> bool {
        matches!(
            self.undo,
            Some(PendingUndo::Request { origin, .. } | PendingUndo::Attaching { origin, .. })
                if self.layout().focused() != origin
        )
    }

    pub(crate) fn queue_undo_input(
        &mut self,
        event: impl FnOnce() -> PendingEvent,
    ) -> Option<Result<(), ()>> {
        match &mut self.undo {
            Some(PendingUndo::Request { input, .. } | PendingUndo::Attaching { input, .. }) => {
                Some(input.push(event))
            }
            _ => None,
        }
    }

    pub(crate) fn undo_offer(&self) -> Option<UndoOffer> {
        if self.undo.is_some() {
            return None;
        }
        self.catalog.undo_offer(Instant::now())
    }

    /// The host can move focus to the restored pane. Deliver the held input there.
    pub(crate) fn undo_follows_focus(&mut self) -> bool {
        let focus = self.layout().focused();
        let restored = focus
            .and_then(|id| self.panes.get(&id))
            .and_then(|pane| pane.process)
            .is_some_and(|process| self.catalog.restores(process.block));
        if restored && let Some(PendingUndo::Request { origin, .. }) = &mut self.undo {
            *origin = focus;
            return true;
        }
        false
    }

    pub(crate) fn cancel_undo(&mut self) {
        if self.catalog.discard_restore() {
            self.undo = None;
            return;
        }
        self.undo = match self.undo.take() {
            Some(PendingUndo::Request { .. } | PendingUndo::Canceled) => {
                Some(PendingUndo::Canceled)
            }
            Some(PendingUndo::Attaching { .. }) | None => None,
        };
    }
}
