//! Deliver terminal events on either side of the desktop's bounded event queue.

use super::{Driver, GridSize};
use crate::session::{Event, PaneEvent, SceneViewer, Viewer, scene_process};
use async_channel::Sender;
use gpui::{App, ClipboardItem};
use kade_client::workspace::CatalogEdit;
use kade_client::{PaneBinding, PaneId};
pub use kade_protocol::terminal::{Event as TerminalEvent, Input};
use std::cell::RefCell;

/// Host replies accepted by a local scene.
pub enum HostEvent {
    /// Start accepting input for a raw PTY.
    Ready,
    /// Deliver decoded output, a host resize, a replay, or a control update.
    Terminal(TerminalEvent),
    /// Interrupt the current input stream before a replay.
    Reconnecting,
}

#[derive(Default)]
pub(crate) struct Services {
    clipboard: RefCell<Option<String>>,
    pub(crate) paints: super::Paints,
    pub(crate) edit: Option<CatalogEdit>,
    delay_catalog: bool,
}

impl Services {
    pub(crate) fn read_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard
            .borrow()
            .clone()
            .map(ClipboardItem::new_string)
    }

    pub(crate) fn write_clipboard(&self, text: String) {
        *self.clipboard.borrow_mut() = Some(text);
    }
}

/// One pane's sender on the desktop's bounded host event channel.
pub struct HostStream {
    pane: PaneId,
    viewer: Viewer,
    events: Sender<Event>,
}
