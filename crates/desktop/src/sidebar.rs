//! Each host remembers its tab list and its temporary pane list in Focus Mode.
//! The window owns the scroll handle shared by the host tab lists.

pub(crate) mod activity;
pub(crate) mod filter;
pub(crate) mod menu;
pub(crate) mod resize;
mod tabs;

use crate::settings::Settings;
use crate::workspace::WorkspaceView;
use gpui::{Pixels, ScrollEvent, ScrollHandle, TouchPhase, px};
use kade_client::PaneId;
use kade_config::SidebarPosition;
use kade_protocol::WindowId;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusMode {
    Terminal,
    Sidebar,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Change {
    OpenedTabs,
    ClosedTabs,
    FocusMode,
}

#[derive(PartialEq)]
struct ActiveTab {
    id: WindowId,
    row: usize,
    height: Pixels,
}

struct Swipe {
    last: Instant,
    distance: Pixels,
}

#[derive(Default)]
pub(crate) struct Sidebar {
    tabs_open: bool,
    focus: Option<FocusMode>,
    swipe: Option<Swipe>,

    /// The pointer is over the controls that hide in Focus Mode.
    pub(crate) edge_controls_visible: bool,

    active_tab: Option<ActiveTab>,
    active_pane: Option<PaneId>,
    pane_scroll: ScrollHandle,
}
