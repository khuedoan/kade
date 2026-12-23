//! Observe the desktop model separately from the last terminal frame submitted to GPUI.

use super::{Driver, GridSize};
use crate::components::navigation::PaneBounds;
use gpui::{App, Bounds, Pixels, Window};
use kade_client::PaneId;
use kade_protocol::WindowId;

/// One visible target tile and its most recent terminal layout.
#[derive(Debug)]
pub struct PaneState {
    /// Stable identity within this window.
    pub id: PaneId,
    /// Expected tile in logical pixels relative to the pane grid, including its gutters.
    pub tile: PaneBounds,
    /// Last measured input bounds in window coordinates, if a terminal has been laid out.
    pub terminal: Option<Bounds<Pixels>>,
    /// Current emulator dimensions, which can differ from the last displayed grid.
    pub grid: GridSize,
    /// Dimensions of the last terminal frame, if one has been prepared.
    pub frame_grid: Option<GridSize>,
    /// Whether the connection is ready for terminal input.
    pub live: bool,
    /// Whether this pane belongs to a floating group.
    pub floating: bool,
}

/// Model observations for a rendered workspace, independent of screen capture.
#[derive(Debug)]
pub struct State {
    /// Active tab identity. Stable through reordering within a run.
    pub tab: WindowId,
    /// Zero-based position of the active tab.
    pub index: usize,
    /// Total number of open tabs.
    pub tabs: usize,
    /// Focused terminal, or none when a file has focus or the tab is empty.
    pub focus: Option<PaneId>,
    /// Terminal tiles in display order. A retained resize frame may still show the old layout.
    pub panes: Vec<PaneState>,
    /// Whether the current tab is zoomed.
    pub zoomed: bool,
    /// Whether the overview is open.
    pub overview: bool,
    /// Current Find query. An empty string indicates an open, empty field.
    pub find: Option<String>,
    /// Occupied sidebar width in logical pixels. Zero when undocked.
    pub sidebar_width: i32,
}
