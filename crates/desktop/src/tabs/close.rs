mod review;
mod target;

use crate::window::input::{ClosingPane, InputState, PendingInput};
use crate::workspace::WorkspaceView;
pub(crate) use review::CloseReview;
pub(crate) use target::CloseRequest;

impl WorkspaceView {
    pub(crate) fn interrupt_close_input(&mut self, input: &mut InputState) {
        if let Some(pending) = input.keyboard.closing.take()
            && !pending.input.is_empty()
            && let Some(id) = pending.origin
        {
            self.pause_pane_input(id);
        }
    }
}
