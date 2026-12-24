use crate::components::WORKSPACE_SIDEBAR_WIDTH;
use crate::components::chrome::metrics;
use crate::hosts::Machines;
use crate::layout::{self, MIN_SPLIT_WIDTH};
use crate::settings::Settings;
use crate::window::Desktop;
use crate::workspace::drag;
use crate::workspace::drag::PaneDrag;
use crate::workspace::split_resize::{numeric_value, resize_actions};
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

impl SidebarWidth {
    pub(crate) fn new(saved: Option<i32>) -> Self {
        Self {
            initial: saved.unwrap_or(WORKSPACE_SIDEBAR_WIDTH),
            resized: None,
            adjusted: None,
        }
    }

    pub(crate) const fn saved_resize(&self) -> Option<i32> {
        self.resized
    }

    fn preferred(&self, configured: Option<i32>) -> i32 {
        self.adjusted
            .or(configured)
            .or(self.resized)
            .unwrap_or(self.initial)
            .clamp(MIN, MAX)
    }

    fn set(&mut self, configured: Option<i32>, width: i32) {
        if let Some(configured) = configured {
            self.adjusted = (width != configured).then_some(width);
        } else {
            self.resized = Some(width);
        }
    }
}

fn limit(window_width: i32) -> i32 {
    (window_width - MIN_SPLIT_WIDTH).clamp(MIN, MAX)
}

pub(crate) struct SidebarDrag {
    origin: Point<Pixels>,
    moved: bool,
    right: bool,

    start: i32,
    preview: i32,
    grid: (i32, i32),
}

impl SidebarDrag {
    pub(crate) fn drag_to(&mut self, position: Point<Pixels>, window_width: i32) -> bool {
        self.moved |= drag::moved_past_click(self.origin, position);
        if !self.moved {
            return false;
        }

        let delta = if self.right {
            self.origin.x - position.x
        } else {
            position.x - self.origin.x
        };
        let width = self
            .start
            .saturating_add(layout::whole_units(delta.round()))
            .clamp(MIN, limit(window_width));

        let changed = self.preview != width;
        self.preview = width;
        changed
    }

    pub(crate) fn release(
        mut self,
        event: &MouseUpEvent,
        window_width: i32,
        reset: i32,
    ) -> Option<i32> {
        self.drag_to(event.position, window_width);
        if !self.moved && event.click_count == 2 {
            return Some(reset);
        }

        (self.preview != self.start).then_some(self.preview)
    }
}

impl Desktop {
    pub(crate) fn docked_sidebar_width(&self, window_width: i32, cx: &App) -> i32 {
        if !self.sidebar.tabs_open() || !self.sidebar.can_dock_sidebar(window_width) {
            return 0;
        }

        let width = match &self.input.drag.pane {
            Some(PaneDrag::Sidebar(drag)) => drag.preview,
            _ => self.settings.sidebar_width(&self.machines, cx),
        };
        width.min(limit(window_width))
    }

    pub(crate) fn reload_sidebar(&mut self, workspace: &Workspace, cx: &mut Context<Self>) {
        let previous = &self.settings.config.workspace;
        let width_changed = previous.sidebar_width != workspace.sidebar_width;
        if width_changed
            || previous.sidebar_position != workspace.sidebar_position
            || previous.sidebar_open != workspace.sidebar_open
        {
            self.cancel_sidebar_resize();
        }

        if width_changed {
            self.machines.update(cx, |hosts, _| {
                hosts.sidebar_width.adjusted = None;
            });
        }
    }

    pub(crate) fn cancel_sidebar_resize(&mut self) {
        if let Some(PaneDrag::Sidebar(drag)) = self
            .input
            .drag
            .pane
            .take_if(|drag| matches!(drag, PaneDrag::Sidebar(_)))
            && self.grid.pane_viewport.size != drag.grid
            && !self.workspace.layout().is_empty()
        {
            self.grid.pane_viewport.size = drag.grid;
            self.fit_drag_terminals();
        }
    }

    pub(crate) fn set_sidebar_width(&mut self, width: i32, cx: &mut Context<Self>) {
        let configured = self.settings.config.workspace.sidebar_width;
        self.machines.update(cx, |hosts, cx| {
            hosts.sidebar_width.set(configured, width);
            cx.notify();
        });

        if configured.is_none() {
            self.machines
                .save_sidebar_width(&mut self.workspace, width, cx);
        }

        cx.notify();
    }

    pub(crate) fn sidebar_handle(
        &self,
        width: i32,
        window_width: i32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let right = self.settings.sidebar_on_right();
        let maximum = limit(window_width);

        let hit = 2. * metrics::STEP;
        let inset = px(layout::logical_pixels(width) - hit + metrics::BORDER);

        let handle = div()
            .id("sidebar-divider")
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(hit))
            .when(right, |handle| handle.right(inset))
            .when(!right, |handle| handle.left(inset))
            .occlude()
            .cursor_col_resize()
            .role(Role::Splitter)
            .aria_label("Sidebar width")
            .aria_orientation(Orientation::Vertical)
            .aria_numeric_value(f64::from(width))
            .aria_numeric_value_step(f64::from(KEY_STEP))
            .aria_min_numeric_value(f64::from(MIN))
            .aria_max_numeric_value(f64::from(maximum))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();

                    if app.input.drag.pane.is_none() {
                        app.sidebar.cancel_swipe();
                        app.input.drag.pane = Some(PaneDrag::Sidebar(SidebarDrag {
                            origin: event.position,
                            moved: false,
                            right,
                            start: width,
                            preview: width,
                            grid: app.grid.pane_viewport.size,
                        }));
                        cx.notify();
                    }
                }),
            );

        resize_actions(
            handle,
            cx,
            move |action, data| {
                let requested = match action {
                    AccessibleAction::Increment => width + KEY_STEP,
                    AccessibleAction::Decrement => width - KEY_STEP,
                    AccessibleAction::SetValue => layout::whole_units(numeric_value(data)?.round()),
                    _ => return None,
                };
                let next = requested.clamp(MIN, maximum);
                (next != width).then_some(next)
            },
            Self::set_sidebar_width,
        )
    }
}

impl Settings {
    pub(super) fn sidebar_width(&self, machines: &Machines, cx: &App) -> i32 {
        machines
            .host_state(cx)
            .map_or(WORKSPACE_SIDEBAR_WIDTH, |hosts| {
                hosts
                    .sidebar_width
                    .preferred(self.config.workspace.sidebar_width)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(right: bool, start: i32) -> SidebarDrag {
        SidebarDrag {
            origin: point_at(400.),
            moved: false,
            start,
            preview: start,
            grid: (880, 720),
            right,
        }
    }

    fn point_at(x: f32) -> Point<Pixels> {
        gpui::point(px(x), px(200.))
    }

    fn release(x: f32, click_count: usize) -> MouseUpEvent {
        MouseUpEvent {
            position: point_at(x),
            click_count,
            ..MouseUpEvent::default()
        }
    }

    #[test]
    fn drag_keeps_the_grab_offset_and_uses_the_last_pointer_position() {
        for (right, wide, narrow, end) in [(false, 1400., 200., 470.), (true, -600., 600., 330.)] {
            let mut sidebar = drag(right, 240);
            assert!(!sidebar.drag_to(point_at(400.), 1120));

            assert!(sidebar.drag_to(point_at(wide), 1120));
            assert_eq!(sidebar.preview, MAX);

            assert!(sidebar.drag_to(point_at(narrow), 1120));
            assert_eq!(sidebar.preview, MIN);

            assert_eq!(sidebar.release(&release(end, 1), 1120, 240), Some(310));
        }
    }

    #[test]
    fn a_narrow_window_constrains_the_drag_without_changing_the_preference() {
        let mut sidebar = drag(false, 240);
        assert!(!sidebar.drag_to(point_at(450.), 720));
        assert_eq!(sidebar.release(&release(450., 1), 720, 288), None);

        assert_eq!(
            drag(false, 240).release(&release(400., 2), 720, 288),
            Some(288)
        );

        assert_eq!(
            drag(false, 240).release(&release(380., 1), 720, 288),
            Some(220)
        );
    }

    #[test]
    fn a_double_click_tolerates_jitter_but_never_resets_a_drag() {
        for right in [false, true] {
            let mut sidebar = drag(right, 300);
            assert!(!sidebar.drag_to(point_at(401.), 1120));
            assert_eq!(sidebar.release(&release(399., 2), 1120, 240), Some(240));

            let mut sidebar = drag(right, 300);
            assert!(sidebar.drag_to(point_at(425.), 1120));
            assert_eq!(sidebar.release(&release(400., 2), 1120, 240), None);
        }

        assert_eq!(drag(false, 240).release(&release(430., 2), 720, 320), None);
    }

    #[test]
    fn a_lua_override_keeps_the_last_saved_width() {
        let mut width = SidebarWidth::new(Some(i32::MAX));
        assert_eq!(width.preferred(None), MAX);

        width.set(None, 320);
        assert_eq!(width.preferred(Some(200)), 200);

        width.set(Some(200), 250);
        assert_eq!(width.preferred(Some(200)), 250);

        width.set(Some(200), 200);
        assert_eq!(width.preferred(None), 320);

        width.set(None, WORKSPACE_SIDEBAR_WIDTH);
        assert_eq!(width.preferred(None), WORKSPACE_SIDEBAR_WIDTH);
    }
}
