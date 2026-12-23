use crate::actions::ClipboardAction;
use crate::components::feedback::Feedback;
use crate::session::{INPUT_CAPACITY, KEY_EVENT_CAPACITY};
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::workspace::WorkspaceView;
use gpui::{Context, Keystroke};
use kade_protocol::terminal::KeyAction;
use std::ops::ControlFlow;

pub(crate) enum PendingEvent {
    Key { key: Keystroke, action: KeyAction },
    Clipboard(ClipboardAction),
    Commit(String),
    Paste(String),
}

pub(crate) enum PendingInput {
    Recording(Vec<PendingEvent>),
    Overflowed,
}

impl Default for PendingInput {
    fn default() -> Self {
        Self::Recording(Vec::new())
    }
}

impl PendingInput {
    pub(crate) fn push(&mut self, event: impl FnOnce() -> PendingEvent) -> Result<(), ()> {
        let Self::Recording(events) = self else {
            return Ok(());
        };

        let event = event();
        let capacity = match event {
            PendingEvent::Key { .. } => KEY_EVENT_CAPACITY,
            _ => INPUT_CAPACITY,
        };
        if events.len() >= capacity {
            *self = Self::Overflowed;
            return Err(());
        }

        events.push(event);
        Ok(())
    }

    pub(crate) const fn is_empty(&self) -> bool {
        matches!(self, Self::Recording(events) if events.is_empty())
    }
}

impl InputState {
    pub(super) fn queue_pending_input(
        &mut self,
        workspace: &mut WorkspaceView,
        feedback: &mut Feedback,
        event: impl FnOnce() -> PendingEvent,
        cx: &mut Context<Desktop>,
    ) -> bool {
        self.cancel_redirected_undo(workspace);

        let event = match self.keyboard.startup.queue(event) {
            ControlFlow::Continue(event) => event,
            ControlFlow::Break(message) => {
                if let Some(message) = message {
                    feedback.show(message, cx);
                }
                return true;
            }
        };

        let result = match workspace.queue_session_input(event) {
            ControlFlow::Break(result) => Some(result),
            ControlFlow::Continue(event) => {
                if let Some(close) = &mut self.keyboard.closing {
                    Some(close.input.push(event))
                } else if let Some(paste) = &mut self.keyboard.pending_paste {
                    Some(paste.input.push(event))
                } else {
                    workspace.queue_undo_input(event)
                }
            }
        };

        if let Some(result) = result {
            if result.is_err() {
                let message = if self.keyboard.pending_paste.is_some() {
                    "Too many keys. Paste canceled and pending input discarded."
                } else {
                    "Too many keys. Pending input discarded."
                };
                feedback.show(message, cx);
            }

            return true;
        }

        false
    }
}
