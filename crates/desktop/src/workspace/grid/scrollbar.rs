use super::{Cell, Desktop, Frame, PaneClock, PaneDrag, Surface};
use gpui::prelude::*;
use gpui::{Div, MouseButton, MouseDownEvent, Pixels, Stateful, div, px, rgb};
use kade_client::PaneId;

const HOLD_MS: u64 = 750;
const FADE_MS: u16 = 180;

#[derive(Default)]
pub(crate) struct ScrollBar {
    shown: Option<u64>,
}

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
