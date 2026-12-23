//! Observe the desktop model separately from the last terminal frame submitted to GPUI.

use super::{Driver, GridSize};
use crate::actions::Page;
use crate::components::Screen;
use crate::components::navigation::PaneBounds;
use crate::layout::Layer;
use crate::window::Desktop;
use anyhow::Result;
use gpui::{App, Bounds, Pixels, Window};
use kade_client::PaneId;
use kade_client::terminal::ScreenStatus as Status;
use kade_protocol::WindowId;
use std::sync::Arc;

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

impl Driver {
    /// Inspect the active tab and expected pane arrangement without requesting another draw.
    #[must_use]
    pub fn state(&self, window: &Window, cx: &App) -> State {
        let app = self.desktop.read(cx);
        let find = app
            .overlay
            .palette
            .as_ref()
            .filter(|palette| matches!(palette.page, Page::FindText { .. }))
            .map(|palette| palette.query.as_str().to_owned());
        let width = Desktop::window_width(window);

        State {
            tab: app.workspace.tabs().current().id,
            index: app.workspace.tabs().active(),
            tabs: app.workspace.tabs().len(),
            focus: app.workspace.focused_pane(),
            panes: target_panes(app, window, cx),
            zoomed: app.workspace.layout().zoomed(),
            overview: app.overlay.tab_overview.is_some(),
            find,
            sidebar_width: app.docked_sidebar_width(width, cx),
        }
    }

    /// Return the last immutable terminal frame. Reading it does not force a new frame.
    #[must_use]
    pub fn screen(&self, id: PaneId, cx: &App) -> Option<Arc<Screen>> {
        let frame = self
            .desktop
            .read(cx)
            .workspace
            .panes()
            .get(&id)?
            .screen()?
            .last_frame();
        frame.visible_screen()?;
        Some(frame.screen)
    }

    /// Return the scrollback position and extent for validation outside timed work.
    ///
    /// # Errors
    /// Returns an error if the pane has closed or libghostty cannot read its scroll state.
    pub fn scroll_position(&self, id: PaneId, cx: &mut App) -> Result<(u64, u64)> {
        use anyhow::Context as _;

        self.desktop.update(cx, |app, _| {
            app.workspace.panes().get(&id).context("pane closed")?;
            Ok(app
                .workspace
                .screen_mut(id)
                .context("pane inactive")?
                .scroll_position()?)
        })
    }
}

fn target_panes(app: &Desktop, window: &Window, cx: &App) -> Vec<PaneState> {
    if !app.workspace.active_tab_in_scope() {
        return Vec::new();
    }
    let Some(id) = app.workspace.focused_display_pane() else {
        return Vec::new();
    };

    let (width, height) = app.dims(window, cx);
    let area = PaneBounds::new(width, height);
    let layers = if app.sidebar.can_dock_sidebar(Desktop::window_width(window)) {
        app.workspace.drag_layers(&app.input, area)
    } else {
        vec![Layer::single(id, area)]
    };

    let mut panes = Vec::new();
    for layer in layers {
        for tile in layer.tiles {
            let Some(pane) = app.workspace.panes().get(&tile.id) else {
                continue;
            };
            let Some(terminal) = pane.screen() else {
                continue;
            };
            let frame = terminal.last_frame();
            panes.push(PaneState {
                id: tile.id,
                tile: tile.bounds(),
                terminal: pane.terminal_bounds.get(),
                grid: terminal.dimensions(),
                frame_grid: frame.visible_screen().map(|_| frame.dimensions),
                live: matches!(pane.status, Status::Live),
                floating: layer.floating.is_some(),
            });
        }
    }

    panes
}
