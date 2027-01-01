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

    fn events(self, paste: Option<String>) -> Option<impl Iterator<Item = PendingEvent>> {
        let Self::Recording(events) = self else {
            return None;
        };

        Some(paste.into_iter().map(PendingEvent::Paste).chain(events))
    }

    pub(crate) const fn is_empty(&self) -> bool {
        matches!(self, Self::Recording(events) if events.is_empty())
    }

    pub(crate) const fn overflowed(&self) -> bool {
        matches!(self, Self::Overflowed)
    }
}

impl Desktop {
    pub(crate) fn replay_input(
        &mut self,
        input: PendingInput,
        paste: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(focus) = self.workspace.layout().focused() else {
            return false;
        };
        let Some(events) = input.events(paste) else {
            self.workspace.pause_pane_input(focus);
            cx.notify();
            return false;
        };
        if !self.workspace.begin_terminal_replay(focus) {
            return false;
        }

        let mut pasted = true;

        for event in events {
            if self.input.keyboard.pending_insert.is_some() {
                break;
            }

            if self.input.keyboard.pending_paste.is_some() {
                self.input.queue_pending_input(
                    &mut self.workspace,
                    &mut self.feedback,
                    || event,
                    cx,
                );
                continue;
            }

            match event {
                PendingEvent::Key {
                    key,
                    action: KeyAction::Release,
                } => {
                    if let Some(id) = self.input.keyboard.held_keys.owners.remove(&key.key) {
                        self.release_terminal_key(id, &key, cx);
                    }
                }
                PendingEvent::Key { key, action } => {
                    self.input.terminal_press(
                        &self.settings,
                        &mut self.workspace,
                        &key,
                        action,
                        cx,
                    );
                }
                PendingEvent::Clipboard(action) => {
                    self.terminal_clipboard(self.workspace.layout().focused(), action, cx);
                }
                PendingEvent::Commit(text) => {
                    self.workspace
                        .send_terminal_commit(&self.settings, &text, cx);
                }
                PendingEvent::Paste(text) => {
                    if !self
                        .workspace
                        .paste_terminal_text(&self.settings, &text, cx)
                    {
                        pasted = false;
                        break;
                    }
                }
            }
        }

        if !self.workspace.finish_terminal_replay(focus, pasted) {
            self.input.keyboard.held_keys.forget_pane(focus);
            self.input.keyboard.pending_paste = None;
            self.input.keyboard.pending_insert = None;
            self.feedback
                .show("Cannot send pending input. Nothing was sent.", cx);
            return false;
        }

        true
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

#[cfg(test)]
mod tests {
    use super::{PendingEvent, PendingInput};
    use gpui::Keystroke;
    use kade_protocol::terminal::KeyAction;

    #[test]
    fn lean_paste_traces() {
        for line in include_str!("../../../tests/fixtures/paste.tsv").lines() {
            let [paste, count, expected]: [&str; 3] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let mut input = PendingInput::default();
            let mut errors = 0;

            for index in 0..count.parse::<usize>().unwrap() {
                let pushed = input.push(|| {
                    if index == 0 {
                        PendingEvent::Key {
                            key: Keystroke::parse("enter").unwrap(),
                            action: KeyAction::Press,
                        }
                    } else {
                        PendingEvent::Commit(index.to_string())
                    }
                });
                errors += usize::from(pushed.is_err());
            }

            assert_eq!(errors, usize::from(expected == "[overflow]"));

            let path = paste.parse::<bool>().unwrap().then(|| "path".to_owned());
            let Some(events) = input.events(path) else {
                assert_eq!(expected, "[overflow]");
                continue;
            };

            let words = events
                .map(|event| match event {
                    PendingEvent::Paste(text) | PendingEvent::Commit(text) => text,
                    PendingEvent::Key { key, .. } => key.key,
                    PendingEvent::Clipboard(_) => panic!("unexpected clipboard action"),
                })
                .collect::<Vec<_>>();
            assert_eq!(format!("[{}]", words.join(",")), expected);
        }
    }
}
