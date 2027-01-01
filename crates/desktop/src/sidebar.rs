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
    compact_pan: Option<Pixels>,
    pub(crate) compact_open: bool,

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

    /// GPUI keeps sending scroll deltas during a fling. Consume each pan only once.
    pub(crate) fn compact_swipe(&mut self, event: &ScrollEvent) -> Option<bool> {
        if event.source != gpui::ScrollSource::Touch {
            return None;
        }
        match event.touch_phase {
            TouchPhase::Started => self.compact_pan = Some(px(0.)),
            TouchPhase::Moved => (),
            TouchPhase::Cancelled | TouchPhase::Ended => {
                self.compact_pan = None;
                return None;
            }
        }
        let delta = event.delta.pixel_delta(px(1.));
        if delta.y.abs() >= delta.x.abs() && delta.y != px(0.) {
            self.compact_pan = None;
            return None;
        }
        let distance = self.compact_pan.as_mut()?;
        *distance += delta.x;
        if distance.abs() < px(40.) {
            return None;
        }
        let next = *distance < px(0.);
        self.compact_pan = None;
        Some(next)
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

#[cfg(test)]
mod tests {
    use super::{Change, FocusMode, Sidebar};
    use crate::session::test_tab;
    use gpui::{ScrollDelta, ScrollEvent, TouchPhase, point, px};
    use kade_config::SidebarPosition;
    use std::time::{Duration, Instant};

    #[test]
    fn focus_mode_never_changes_the_saved_tab_list() {
        for open in [false, true] {
            let mut list = Sidebar::default();
            list.set_tabs_open(open);

            list.toggle_focus_mode();
            assert_eq!(list.focus_mode(), Some(FocusMode::Terminal));
            assert_eq!(list.toggle(), Change::FocusMode);
            assert_eq!(list.focus_mode(), Some(FocusMode::Sidebar));

            list.reset_panes();
            assert_eq!(list.focus_mode(), Some(FocusMode::Terminal));

            list.toggle_focus_mode();
            assert_eq!(list.focus_mode(), None);
            assert_eq!(list.tabs_open(), open);
        }
    }

    #[test]
    fn redraws_preserve_manual_scroll_but_reselection_and_reflow_reveal_the_tab() {
        let mut list = Sidebar::default();
        let first = test_tab("a");
        let second = test_tab("b");

        assert_eq!(list.tab_to_reveal(first, Some(7), px(400.)), Some(7));
        assert_eq!(list.tab_to_reveal(first, Some(7), px(400.)), None);
        assert_eq!(list.tab_to_reveal(first, Some(7), px(300.)), Some(7));
        assert_eq!(list.tab_to_reveal(first, Some(6), px(300.)), Some(6));
        assert_eq!(list.tab_to_reveal(second, Some(6), px(300.)), Some(6));

        list.request_tab_reveal();
        assert_eq!(list.tab_to_reveal(second, Some(6), px(300.)), Some(6));
        assert_eq!(list.tab_to_reveal(second, None, px(300.)), None);
        assert_eq!(list.tab_to_reveal(second, Some(6), px(300.)), Some(6));
    }

    fn gesture(phase: TouchPhase, dx: f32) -> ScrollEvent {
        ScrollEvent {
            touch_phase: phase,
            delta: ScrollDelta::Pixels(point(px(dx), px(0.))),
            ..ScrollEvent::default()
        }
    }

    #[test]
    fn compact_swipes_ignore_vertical_motion_and_fling_repeats() {
        let mut list = Sidebar::default();
        let mut pan = |phase, x, y| {
            list.compact_swipe(&ScrollEvent {
                source: gpui::ScrollSource::Touch,
                delta: ScrollDelta::Pixels(point(px(x), px(y))),
                ..gesture(phase, x)
            })
        };
        assert_eq!(pan(TouchPhase::Started, -20., 0.), None);
        assert_eq!(pan(TouchPhase::Moved, -24., 0.), Some(true));
        assert_eq!(pan(TouchPhase::Moved, -100., 0.), None);
        assert_eq!(pan(TouchPhase::Started, 10., 30.), None);
        assert_eq!(pan(TouchPhase::Moved, 50., 0.), None);
        assert_eq!(pan(TouchPhase::Started, 25., 0.), None);
        assert_eq!(pan(TouchPhase::Cancelled, 20., 0.), None);
        assert_eq!(pan(TouchPhase::Moved, 50., 0.), None);
        assert_eq!(pan(TouchPhase::Started, 50., 0.), Some(false));
    }

    #[test]
    fn a_cancelled_swipe_never_toggles_the_sidebar() {
        let now = Instant::now();
        let mut list = Sidebar::default();
        let edge = SidebarPosition::Left;
        assert!(!list.should_toggle(&gesture(TouchPhase::Started, 24.), edge, now));
        assert!(!list.should_toggle(&gesture(TouchPhase::Cancelled, 24.), edge, now));
        assert!(!list.should_toggle(&gesture(TouchPhase::Moved, 24.), edge, now));
    }

    #[test]
    fn separate_gestures_cannot_combine_to_open_the_sidebar() {
        let now = Instant::now();
        let mut list = Sidebar::default();
        let edge = SidebarPosition::Left;
        let start = gesture(TouchPhase::Started, 24.);
        assert!(!list.should_toggle(&start, edge, now));
        assert!(!list.should_toggle(&start, edge, now));
        assert!(list.should_toggle(&gesture(TouchPhase::Moved, 24.), edge, now));
    }

    #[test]
    fn the_final_delta_counts_but_no_distance_survives_the_end() {
        let now = Instant::now();
        let mut list = Sidebar::default();
        let edge = SidebarPosition::Right;
        let end = gesture(TouchPhase::Ended, -24.);
        let update = gesture(TouchPhase::Moved, -24.);

        assert!(!list.should_toggle(&end, edge, now));
        assert!(!list.should_toggle(&update, edge, now));
        assert!(list.should_toggle(&end, edge, now));
    }

    #[test]
    fn swipes_respect_the_docked_edge_the_timeout_and_the_visible_list() {
        let now = Instant::now();
        let later = now + Duration::from_millis(200);

        for (edge, dx) in [
            (SidebarPosition::Left, px(20.)),
            (SidebarPosition::Right, px(-20.)),
        ] {
            let mut list = Sidebar::default();
            assert!(!list.swiped(dx, now, edge));
            assert!(!list.swiped(dx, later, edge));
            assert!(!list.swiped(-dx, later, edge));
            assert!(!list.swiped(dx, later, edge));
            assert!(list.swiped(dx, later, edge));

            assert_eq!(list.toggle(), Change::OpenedTabs);
            assert!(!list.swiped(dx * 2., later, edge));

            assert!(!list.swiped(-dx, later, edge));
            list.cancel_swipe();
            assert!(!list.swiped(-dx, later, edge));

            list.toggle_focus_mode();
            assert!(!list.swiped(-dx * 2., later, edge));
            assert!(list.swiped(dx * 2., later, edge));

            list.exit_focus_mode();
            assert_eq!(list.toggle(), Change::ClosedTabs);
        }
    }
}
