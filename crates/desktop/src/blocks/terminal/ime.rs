use gpui::{App, Bounds, InputHandler, Pixels, SharedString, UTF16Selection, WeakEntity, Window};
use kade_client::PaneId;
use std::ops::Range;

pub(crate) struct Composition {
    pub(crate) pane: PaneId,
    pub(crate) text: SharedString,
    selection: Range<usize>,
    private: bool,
}
