use super::grid::ScrollDrag;
use super::split_resize::{self, SplitDrag};
use crate::layout::{self, Tile};
use crate::sidebar::resize::SidebarDrag;
use gpui::prelude::*;
use gpui::{
    DispatchPhase, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ResizeEdge, Window, canvas, div, px,
};

pub(crate) enum PaneDrag {
    Scroll(ScrollDrag),
    Sidebar(SidebarDrag),
    Split(SplitDrag),
    Floating(FloatingDrag),
}

pub(crate) struct FloatingDrag {
    tile: Tile,
    pub(super) preview: Tile,

    start: Point<Pixels>,
    gesture: Gesture,
    button: MouseButton,
}

#[derive(Clone, Copy)]
enum Gesture {
    Move,
    Edge(ResizeEdge),
    Resize(ResizeEdge),
}
