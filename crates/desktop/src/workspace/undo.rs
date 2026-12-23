//! A host can reply to Undo before either the catalog or the terminal screen arrives.

use crate::hosts::HostViewId;

use super::MAX_LOCAL_TABS;
use crate::window::input::{PendingEvent, PendingInput};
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
