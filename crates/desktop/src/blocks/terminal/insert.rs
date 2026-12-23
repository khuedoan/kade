use crate::blocks::preview::{ActiveTransfer, Upload};
use crate::components::feedback::Feedback;
use crate::window::Desktop;
use crate::window::input::{InputState, PendingInput};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{Context, Div, Role, Stateful, div, px, rgb};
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

impl Desktop {
    pub(in crate::blocks) fn finish_paste(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<PendingInput> {
        let pending = self.input.keyboard.pending_paste.take()?;
        cx.notify();

        if pending.input.overflowed() {
            return None;
        }

        let pane = pending.pane;
        if cx.active_window() != Some(pending.window)
            || !self.machines.is_visible_host(cx)
            || self.workspace.layout().focused() != Some(pane)
            || !self.workspace.live_input(pane)
            || self.workspace.panes()[&pane].claim_key != pending.claim
            || self.input.keyboard.composition.is_some()
            || pending.transfer.is_none() && !self.accepts_composition(pane)
        {
            self.feedback
                .show("Paste canceled because the target changed", cx);
            return None;
        }

        Some(pending.input)
    }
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

    pub(in crate::blocks) fn begin_paste(
        &mut self,
        workspace: &WorkspaceView,
        feedback: &mut Feedback,
        task: gpui::Task<()>,
        transfer: Option<ActiveTransfer>,
        cx: &mut Context<Desktop>,
    ) {
        let Some(pane) = workspace.layout().focused() else {
            return feedback.show("Focus a live terminal first", cx);
        };
        let Some(window) = cx.active_window().filter(|_| workspace.live_input(pane)) else {
            return feedback.show("Focus a live terminal first", cx);
        };

        self.keyboard.pending_paste = Some(PendingPaste {
            _task: task,
            window,
            pane,
            claim: workspace.panes()[&pane].claim_key,
            input: PendingInput::default(),
            transfer,
        });
        cx.notify();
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
