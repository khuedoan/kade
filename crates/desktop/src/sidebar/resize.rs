use crate::layout::{self, MIN_SPLIT_WIDTH};
use gpui::prelude::*;
use gpui::{
    AccessibleAction, App, MouseButton, MouseDownEvent, MouseUpEvent, Orientation, Pixels, Point,
    Role, div, px,
};
use kade_config::Workspace;

const MIN: i32 = Workspace::MIN_SIDEBAR_WIDTH;
const MAX: i32 = Workspace::MAX_SIDEBAR_WIDTH;
const KEY_STEP: i32 = 8;

pub(crate) struct SidebarWidth {
    initial: i32,
    resized: Option<i32>,
    adjusted: Option<i32>,
}

pub(crate) struct SidebarDrag {
    origin: Point<Pixels>,
    moved: bool,
    right: bool,

    start: i32,
    preview: i32,
    grid: (i32, i32),
}
