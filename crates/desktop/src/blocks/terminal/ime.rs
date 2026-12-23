use crate::window::Desktop;
use gpui::{App, Bounds, InputHandler, Pixels, SharedString, UTF16Selection, WeakEntity, Window};
use kade_client::PaneId;
use std::ops::Range;

pub(crate) struct Composition {
    pub(crate) pane: PaneId,
    pub(crate) text: SharedString,
    selection: Range<usize>,
    private: bool,
}

pub(crate) struct Handler {
    pub(crate) app: WeakEntity<Desktop>,
    pub(crate) pane: PaneId,
    pub(crate) cursor: Option<Bounds<Pixels>>,
}
