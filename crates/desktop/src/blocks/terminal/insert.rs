use crate::blocks::preview::{ActiveTransfer, Upload};
use crate::window::input::{InputState, PendingInput};
use gpui::prelude::*;
use kade_client::PaneId;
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
