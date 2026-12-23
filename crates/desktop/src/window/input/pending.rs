use crate::actions::ClipboardAction;
use gpui::{Context, Keystroke};
use kade_protocol::terminal::KeyAction;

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

impl PendingInput {
    pub(crate) const fn is_empty(&self) -> bool {
        matches!(self, Self::Recording(events) if events.is_empty())
    }
}
