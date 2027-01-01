mod review;
mod target;

pub(crate) use review::CloseReview;
pub(crate) use target::CloseRequest;

use crate::window::Desktop;
use crate::window::input::{ClosingPane, InputState, PendingInput};
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::{PaneBinding, PaneId};
use kade_protocol::BlockId;

impl Desktop {
    pub(super) fn finish_close_input(&mut self, pending: ClosingPane, cx: &mut Context<Self>) {
        if pending.input.is_empty()
            || !self.workspace.active_tab_in_scope()
            || !self.machines.is_visible_host(cx)
        {
            return;
        }

        let focus = self.workspace.layout().focused();
        if let Some(PaneBinding {
            pane: next,
            process,
        }) = pending.destination
            && self.accepts_composition(next)
            && self.workspace.current_tab_session() == pending.session
            && self.workspace.panes()[&next].process == Some(process)
            && self.workspace.panes()[&next].tx.is_some()
        {
            self.replay_input(pending.input, None, cx);
            return;
        }

        if let Some(id) = focus {
            self.workspace.pause_pane_input(id);
        }
        self.feedback
            .show("The target shell changed. Pending input discarded.", cx);
    }
}

impl WorkspaceView {
    pub(crate) fn placed_block(&self, block: BlockId) -> Option<PaneId> {
        let process = self.catalog().live_block(block)?.process;
        self.panes().iter().find_map(|(&id, pane)| {
            (pane.process == Some(process) && self.layout().contains(id)).then_some(id)
        })
    }

    pub(crate) fn can_close_pane(&self) -> bool {
        self.can_close_tab(self.tabs().current().id) || self.split_target().is_some()
    }

    pub(crate) fn hold_tab_close_input(&mut self, input: &mut InputState, closing: &[usize]) {
        let active = self.tabs().active();
        if !closing.contains(&active) {
            return;
        }

        let session = self.current_tab_session();
        let next = (active + 1..self.tabs().len())
            .chain((0..active).rev())
            .find(|index| !closing.contains(index))
            .map(|index| &self.tabs()[index])
            .filter(|tab| self.tab_session(tab) == session)
            .and_then(|tab| tab.layout.focused());
        self.hold_close_input(input, next);
    }

    fn hold_close_input(&mut self, input: &mut InputState, next: Option<PaneId>) {
        input.cancel_pending_input(self);
        let destination = next.and_then(|pane| {
            Some(PaneBinding {
                pane,
                process: self.panes().get(&pane)?.process?,
            })
        });
        input.keyboard.closing = Some(ClosingPane {
            origin: self.layout().focused(),
            session: self.current_tab_session(),
            destination,
            input: PendingInput::default(),
        });
    }

    pub(crate) fn interrupt_close_input(&mut self, input: &mut InputState) {
        if let Some(pending) = input.keyboard.closing.take()
            && !pending.input.is_empty()
            && let Some(id) = pending.origin
        {
            self.pause_pane_input(id);
        }
    }
}
