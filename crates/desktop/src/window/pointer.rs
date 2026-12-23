use super::Desktop;
use gpui::{
    Bounds, Context, Div, InteractiveElement as _, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
};
use kade_client::PaneId;
use kade_protocol::terminal::{Input, MouseAction, MouseButton as TerminalButton};
use kade_terminal::TerminalLink;

const BUTTONS: [(MouseButton, TerminalButton); 3] = [
    (MouseButton::Left, TerminalButton::Left),
    (MouseButton::Middle, TerminalButton::Middle),
    (MouseButton::Right, TerminalButton::Right),
];

#[derive(Clone, Copy)]
pub(crate) struct Press {
    pub(super) pane: PaneId,
    bounds: Bounds<Pixels>,
}

pub(crate) struct LinkPress {
    pub(super) pane: PaneId,
    position: Point<Pixels>,
    target: TerminalLink,
}

#[derive(Clone, Copy)]
pub(crate) struct HitTarget {
    pub(crate) id: PaneId,
    pub(crate) draggable: bool,
    pub(crate) floating: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    Terminal,
    DragPane,
    MoveFloat,
}
