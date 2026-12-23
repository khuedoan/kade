mod clock;
mod content;
mod drop;
mod find;
mod header;
mod scrollbar;
mod title;
mod transition;

pub(crate) use self::clock::PaneClock;
pub(crate) use self::scrollbar::{ScrollBar, ScrollDrag};
pub(crate) use self::transition::LayoutFrame;
use super::drag::PaneDrag;
use crate::blocks::{Block, terminal};
use crate::components::chrome;
use crate::components::chrome::metrics::{BUTTON, WINDOW_CONTROLS_HEIGHT};
use crate::components::navigation::{PaneBounds, with_workspace_gutters};
use crate::layout::{self, Layer, Layout, Tile};
use crate::settings::Settings;
use crate::sidebar::Sidebar;
use crate::window::input::InputState;
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{App, Div, Edges, Window, div, px, rgb};
use kade_client::PaneId;
use kade_config::SidebarPosition;
use kade_protocol::api::window::SplitAxis;
use kade_protocol::terminal::{Geometry, GridSize};
use kade_terminal::ViewportCursor;
use std::time::Duration;

/// Where the visible panes were last drawn.
pub(crate) struct Grid {
    pub(crate) pane_viewport: PaneViewport,
    pub(super) layout_frame: Option<LayoutFrame>,
    pub(crate) pane_clock: PaneClock,
}

impl Grid {
    /// Draw a preview again when its animation or the pane layout needs it.
    pub(crate) fn schedule_preview(&mut self, frame: &Frame, cx: &Context<Desktop>) {
        self.pane_clock
            .preview(frame, self.layout_frame.as_ref(), cx);
    }
}
const CURSOR_BLINK_MS: u64 = 500;

#[derive(Default)]
pub(crate) struct CursorBlink {
    start: Option<(ViewportCursor, u64)>,
}

impl CursorBlink {
    pub(crate) const fn is_running(&self) -> bool {
        self.start.is_some()
    }

    pub(crate) const fn reset(&mut self) {
        self.start = None;
    }

    fn phase(&mut self, cursor: ViewportCursor, now: u64) -> (bool, u64) {
        let start = self.start.get_or_insert((cursor, now));
        if start.0 != cursor {
            *start = (cursor, now);
        }

        let elapsed = now - start.1;
        let next = now.saturating_add(CURSOR_BLINK_MS - elapsed % CURSOR_BLINK_MS);
        ((elapsed / CURSOR_BLINK_MS).is_multiple_of(2), next)
    }
}

pub(crate) struct Frame {
    now_ms: u64,
    next_ms: Option<u64>,
    animating: bool,
    window_active: bool,
}

impl Frame {
    const fn new(now_ms: u64, window_active: bool) -> Self {
        Self {
            now_ms,
            next_ms: None,
            animating: false,
            window_active,
        }
    }

    fn millis(duration: Duration) -> u64 {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
    }

    fn cursor_visible(&mut self, blink: &mut CursorBlink, cursor: Option<ViewportCursor>) -> bool {
        if self.window_active
            && let Some(cursor) = cursor.filter(|c| c.visible && c.blinking)
        {
            let (visible, deadline) = blink.phase(cursor, self.now_ms);
            self.wake_at(deadline);
            visible
        } else {
            blink.reset();
            true
        }
    }

    pub(crate) const fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub(crate) fn wake_at(&mut self, deadline: u64) {
        self.next_ms = Some(self.next_ms.map_or(deadline, |next| next.min(deadline)));
    }

    fn wake_after(&mut self, delay: Option<Duration>) {
        if let Some(delay) = delay {
            self.wake_at(self.now_ms.saturating_add(Self::millis(delay)));
        }
    }

    pub(crate) fn terminal(
        &mut self,
        terminal: &mut terminal::Emulator,
    ) -> anyhow::Result<terminal::Frame> {
        if let Ok(Some(deadline)) = terminal.tick_kitty_animations(self.now_ms) {
            self.wake_at(deadline);
        }

        let screen = terminal.frame();
        self.wake_after(terminal.render_delay());
        screen
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Plain,
    Outline,
    Card,
    Floating,
}

impl Surface {
    const fn border(self) -> f32 {
        if matches!(self, Self::Plain) {
            0.
        } else {
            chrome::metrics::BORDER
        }
    }

    fn title_height(self, top: i32) -> f32 {
        let mut height = chrome::PANE_HEADER_HEIGHT;
        if top == 0 && matches!(self, Self::Plain | Self::Outline) {
            height += chrome::metrics::HEADER_CENTER - self.border() - height / 2.;
        }
        height
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Visible,
    Hidden,
    OnHover,
}

#[derive(Default)]
pub(crate) struct PaneViewport {
    pub(crate) size: (i32, i32),
    single_surface: bool,
    controls: (f32, f32),
}

struct PaneGrid {
    layers: Vec<Layer>,
    focus: Option<PaneId>,
    title_actions: title::Actions,
}

struct GridStyle {
    docked: Surface,
    header: Header,
    selected: Focus,
    unfocused: Focus,
    several: bool,
}

struct MeasuredTile {
    rect: PaneBounds,
    surface: Surface,
    header: Header,
    title_layout: header::TitleLayout,
    controls: (f32, f32),
    under_controls: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Selected { highlight: bool },
    Normal,
    Dimmed,
}

struct Cell {
    id: PaneId,
    layout: MeasuredTile,
    joined: Edges<bool>,
    title_actions: title::Actions,
    focus: Focus,
    drag_handle: bool,
    titlebar: bool,
}

impl Cell {
    const fn border(&self) -> f32 {
        self.layout.surface.border()
    }

    fn width(&self) -> f32 {
        layout::logical_pixels(self.layout.rect.width().max(1))
    }

    fn height(&self) -> f32 {
        layout::logical_pixels(self.layout.rect.height().max(1))
    }
}
