//! Each host remembers its tab list and its temporary pane list in Focus Mode.
//! The window owns the scroll handle shared by the host tab lists.

pub(crate) mod activity;
pub(crate) mod filter;
pub(crate) mod menu;
pub(crate) mod panes;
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

impl Sidebar {
    pub(crate) const fn tabs_open(&self) -> bool {
        self.tabs_open
    }

    pub(crate) const fn focus_mode(&self) -> Option<FocusMode> {
        self.focus
    }

    pub(crate) const fn set_tabs_open(&mut self, open: bool) {
        if self.tabs_open != open {
            self.cancel_swipe();
            self.tabs_open = open;
        }
    }

    /// Show the tab list and remember that it is open.
    pub(crate) fn open_tabs(&mut self, settings: &Settings, workspace: &mut WorkspaceView) {
        if !self.tabs_open {
            self.set_tabs_open(true);
            self.remember_tabs(settings, workspace);
        }
    }

    /// A configured value takes priority over the last manual change.
    pub(crate) fn remember_tabs(&self, settings: &Settings, workspace: &mut WorkspaceView) {
        if settings.config.workspace.sidebar_open.is_none() {
            workspace.remember_sidebar_open(self.tabs_open);
        }
    }

    pub(crate) const fn toggle(&mut self) -> Change {
        self.cancel_swipe();

        if let Some(mode) = &mut self.focus {
            *mode = match mode {
                FocusMode::Terminal => FocusMode::Sidebar,
                FocusMode::Sidebar => FocusMode::Terminal,
            };
            return Change::FocusMode;
        }

        self.tabs_open = !self.tabs_open;
        if self.tabs_open {
            Change::OpenedTabs
        } else {
            Change::ClosedTabs
        }
    }

    pub(crate) const fn toggle_focus_mode(&mut self) {
        self.cancel_swipe();
        self.focus = match self.focus {
            None => Some(FocusMode::Terminal),
            Some(_) => None,
        };
    }

    pub(crate) const fn exit_focus_mode(&mut self) {
        self.cancel_swipe();
        self.focus = None;
    }

    pub(crate) const fn close_pane_list(&mut self) {
        if self.focus.is_some() {
            self.cancel_swipe();
            self.focus = Some(FocusMode::Terminal);
        }
    }

    const fn cancel_swipe(&mut self) {
        self.swipe = None;
    }

    pub(crate) fn should_toggle(
        &mut self,
        event: &ScrollEvent,
        edge: SidebarPosition,
        now: Instant,
    ) -> bool {
        if event.touch_phase == TouchPhase::Started {
            self.cancel_swipe();
        }

        let delta = event.delta.pixel_delta(px(18.));
        if event.touch_phase == TouchPhase::Cancelled
            || event.shift
            || delta.x.abs() <= delta.y.abs() * 1.5
        {
            self.cancel_swipe();
            return false;
        }

        let toggle = self.swiped(delta.x, now, edge);
        if event.touch_phase == TouchPhase::Ended {
            self.cancel_swipe();
        }
        toggle
    }

    fn swiped(&mut self, delta: Pixels, now: Instant, edge: SidebarPosition) -> bool {
        let distance = match self.swipe.take() {
            Some(swipe)
                if now.duration_since(swipe.last) < Duration::from_millis(200)
                    && (swipe.distance > px(0.)) == (delta > px(0.)) =>
            {
                swipe.distance + delta
            }
            _ => delta,
        };

        if distance.abs() < px(40.) {
            self.swipe = Some(Swipe {
                last: now,
                distance,
            });
            return false;
        }

        let opening = match edge {
            SidebarPosition::Left => distance > px(0.),
            SidebarPosition::Right => distance < px(0.),
        };
        let visible = self
            .focus
            .map_or(self.tabs_open, |mode| mode == FocusMode::Sidebar);

        opening != visible
    }

    fn tab_to_reveal(&mut self, id: WindowId, row: Option<usize>, height: Pixels) -> Option<usize> {
        let next = row.map(|row| ActiveTab { id, row, height });
        if next == self.active_tab {
            return None;
        }

        self.active_tab = next;
        row
    }

    pub(crate) const fn request_tab_reveal(&mut self) {
        self.active_tab = None;
    }

    fn pane_scroll(&mut self, focused: Option<PaneId>, order: &[PaneId]) -> &ScrollHandle {
        if self.active_pane != focused {
            if let Some(index) = order.iter().position(|&id| Some(id) == focused) {
                self.pane_scroll.scroll_to_item(index);
            }

            self.active_pane = focused;
        }

        &self.pane_scroll
    }

    pub(crate) const fn request_pane_reveal(&mut self) {
        self.active_pane = None;
    }

    pub(crate) fn reset_panes(&mut self) {
        self.pane_scroll = ScrollHandle::new();
        self.request_pane_reveal();
        self.close_pane_list();
    }
}
