mod actions;
mod grid;
mod preview;
#[cfg(feature = "scene")]
mod probe;
use super::drag::DragLabel;
use super::list::ListedTab;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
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

impl DraggedSelection {
    fn can_drop(&self, current: &Rc<Vec<WindowId>>, target: WindowId) -> bool {
        Rc::ptr_eq(&self.marked, current) && !current.contains(&target)
    }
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

impl WorkspaceView {
    fn overview_tabs(&self, overlay: &Overlay) -> (Vec<WindowId>, usize) {
        let tabs: Vec<_> = self.listed_ids(self.preferences().session_scope).collect();
        let selected = overlay.tab_overview.as_ref().map(|view| view.selected);
        let at = grid::selected_index(&tabs, selected, self.tabs().current().id);
        (tabs, at)
    }
}
