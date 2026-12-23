use super::{Frame, PaneDrag};
use gpui::prelude::*;
use gpui::{Div, MouseButton, MouseDownEvent, Pixels, Stateful, div, px, rgb};
use kade_client::PaneId;

#[derive(Clone, Copy)]
struct Thumb {
    height: f32,
    travel: f32,
    position: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollDrag {
    pub(crate) pane: PaneId,
    start: Pixels,
    previous: Pixels,
    last_row: f32,
    thumb: Thumb,
}
