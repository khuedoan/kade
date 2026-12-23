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
