mod actions;
mod grid;
mod preview;
#[cfg(feature = "scene")]
mod probe;
use super::drag::DragLabel;
use super::list::ListedTab;
use gpui::prelude::*;
use gpui::{
    ClickEvent, Div, Keystroke, MouseButton, Role, ScrollStrategy, SharedString, Stateful, Toggled,
    UniformListScrollHandle, Window, div, px, rgb, svg, uniform_list,
};
use kade_protocol::WindowId;
use std::rc::Rc;

struct DraggedSelection {
    key: WindowId,
    marked: Rc<Vec<WindowId>>,
}

/// One tab in the grid, in display order.
struct Card {
    target: WindowId,
    slot: usize,
    selected: bool,
}

pub(crate) struct Overview {
    selected: WindowId,
    marked: Rc<Vec<WindowId>>,

    scroll: UniformListScrollHandle,
    revealed: Option<(usize, grid::Grid)>,
    #[cfg(feature = "scene")]
    paints: probe::Paints,
}
