//! A host can reply to Undo before either the catalog or the terminal screen arrives.

use crate::hosts::HostViewId;

use super::MAX_LOCAL_TABS;
use crate::window::input::{PendingEvent, PendingInput};
use crate::workspace::WorkspaceView;
use kade_client::workspace::{Restored, UndoOffer};
use kade_client::{PaneId, Result};
use kade_protocol::{SessionId, WindowId};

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
