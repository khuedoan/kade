use crate::blocks::preview::{ActiveTransfer, Upload};
use crate::window::input::{InputState, PendingInput};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use kade_client::PaneId;
use kade_client::terminal::ScreenStatus as Status;
use kade_protocol::terminal::ControlState;
use kade_terminal::{Paste, PasteConfirmation};

pub(crate) struct PendingPaste {
    _task: gpui::Task<()>,
    pub pane: PaneId,
    window: gpui::AnyWindowHandle,
    claim: [u8; 16],

    pub input: PendingInput,
    pub transfer: Option<ActiveTransfer>,
}

pub(crate) struct PendingInsert {
    pub pane: PaneId,
    pub claim: [u8; 16],
    pub content: Insertion,
}

pub(crate) enum Insertion {
    Upload(Vec<Upload>),
    Paste(PasteConfirmation),
}

impl InputState {
    pub(crate) fn cancel_pane_insert(&mut self, id: PaneId) {
        self.keyboard.composition.take_if(|state| state.pane == id);
        self.keyboard
            .pending_paste
            .take_if(|pending| pending.pane == id);
        self.keyboard
            .pending_insert
            .take_if(|pending| pending.pane == id);
    }
}

impl WorkspaceView {
    pub(crate) fn live_input(&self, id: PaneId) -> bool {
        self.panes().get(&id).is_some_and(|pane| {
            matches!(pane.status, Status::Live)
                && !pane.input_paused
                && matches!(pane.control, None | Some(ControlState::Controlling))
        })
    }
}
