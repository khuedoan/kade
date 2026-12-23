use super::drag::PaneDrag;
use crate::components::navigation::PaneBounds;
use crate::layout::{self, Divider, Layout};
#[cfg(target_os = "macos")]
use crate::platform::macos;
use crate::window;
use crate::window::Desktop;
use gpui::accesskit::ActionData;
use gpui::prelude::*;
use gpui::{
    AccessibleAction, App, Div, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Orientation,
    Pixels, Point, Role, Size, Stateful, Window, div, px, size,
};
use kade_client::PaneId;
use kade_config::commands::{Direction, SplitStep};
use kade_protocol::{ProcessRef, WindowId};

use kade_protocol::api::window::{
    LayoutEdit, PanePercent, SplitAxis, SplitPlacement, SplitRatio, SplitResize,
};

pub(crate) fn numeric_value(data: Option<&ActionData>) -> Option<f64> {
    let value = match data? {
        ActionData::NumericValue(value) => *value,
        ActionData::Value(value) => value.parse().ok()?,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

pub(crate) fn resize_actions(
    mut handle: Stateful<Div>,
    cx: &Context<Desktop>,
    offset: impl Fn(AccessibleAction, Option<&ActionData>) -> Option<i32> + Copy + 'static,
    commit: impl Fn(&mut Desktop, i32, &mut Context<Desktop>) + Copy + 'static,
) -> Stateful<Div> {
    for action in [
        AccessibleAction::Increment,
        AccessibleAction::Decrement,
        AccessibleAction::SetValue,
    ] {
        let app = cx.weak_entity();
        handle = handle.on_a11y_action(action, move |data, _, cx| {
            if let Some(next) = offset(action, data) {
                window::update_if_alive(&app, cx, |app, cx| commit(app, next, cx));
            }
        });
    }
    handle
}

const SPLIT_STEP: f64 = 0.05;

#[derive(Clone, Copy)]
pub(crate) enum Adjustment {
    Step(SplitStep),
    Edge(Direction, PanePercent),
}

enum ResizeTarget {
    File,
    Terminal {
        divider: Divider,
        hosted: HostedDivider,
    },
}

struct HostedDivider {
    tab: WindowId,
    first: ProcessRef,
    second: ProcessRef,
}

#[derive(Clone, Copy)]
pub(crate) struct SplitDrag {
    divider: Divider,

    origin: Point<Pixels>,
    offset: i32,
    limits: (i32, i32),

    snap_radius: i32,
    center_latched: bool,
    #[cfg(target_os = "macos")]
    haptic_feedback: bool,
    moved: bool,
}

impl SplitDrag {
    fn radius(span: i32, distance: i32) -> i32 {
        (distance / 3).min(span / 32).min(7)
    }

    fn new(divider: Divider, origin: Point<Pixels>, first_min: i32, second_min: i32) -> Self {
        let span = divider.span();
        let tenth = span / 10 + i32::from(span % 10 != 0);
        let offset = divider.offset;
        let mut min = first_min.max(tenth);
        let mut max = span - second_min.max(tenth);
        if min > max {
            min = tenth;
            max = span - tenth;
        }

        Self {
            divider,
            origin,
            offset,
            limits: (min.min(offset), max.max(offset)),
            snap_radius: Self::radius(span, (offset - span / 2).abs()),
            center_latched: false,
            #[cfg(target_os = "macos")]
            haptic_feedback: false,
            moved: false,
        }
    }

    pub(super) const fn preview(self) -> Divider {
        let mut divider = self.divider;
        divider.offset = self.offset;
        divider
    }

    fn is_drag(&self, point: Point<Pixels>) -> bool {
        self.moved || super::drag::moved_past_click(self.origin, point)
    }

    fn update(&mut self, point: Point<Pixels>, modifiers: Modifiers) -> bool {
        self.moved = self.is_drag(point);
        let previous = self.offset;
        let raw = self.position(point);
        let span = self.divider.span();
        let center = span / 2;
        let distance = (raw - center).abs();

        self.snap_radius = self.snap_radius.max(Self::radius(span, distance));
        let radius = self.snap_radius;
        let enabled = !modifiers.alt && (self.limits.0..=self.limits.1).contains(&center);
        self.offset = if enabled && distance <= radius && radius > 0 {
            self.center_latched = true;
            center
        } else if enabled && distance < 3 * radius {
            let travel = (3 * (distance - radius) + 1) / 2;
            center + (raw - center).signum() * travel
        } else {
            self.center_latched = false;
            raw
        };

        previous != self.offset
    }

    pub(super) fn drag_to(&mut self, point: Point<Pixels>, modifiers: Modifiers) -> bool {
        #[cfg(target_os = "macos")]
        let latched = self.center_latched;
        let changed = self.update(point, modifiers);

        #[cfg(target_os = "macos")]
        if self.haptic_feedback && changed && self.center_latched && !latched {
            macos::alignment_feedback();
        }

        changed
    }

    pub(super) fn release(mut self, event: &MouseUpEvent) -> i32 {
        if event.click_count == 2 && !self.is_drag(event.position) {
            return (self.divider.span() / 2).clamp(self.limits.0, self.limits.1);
        }

        self.drag_to(event.position, event.modifiers);
        self.offset
    }

    fn step_offset(&self, pane: PaneId, action: SplitStep) -> i32 {
        let increase = match action {
            SplitStep::Grow => self.divider.first == pane,
            SplitStep::Shrink => self.divider.second == pane,
        };
        let step =
            layout::whole_units((f64::from(self.divider.span()) * SPLIT_STEP).round()).max(1);
        let delta = if increase { step } else { -step };
        self.offset
            .saturating_add(delta)
            .clamp(self.limits.0, self.limits.1)
    }

    fn offset_at_ratio(&self, ratio: f64) -> i32 {
        #[expect(
            clippy::float_cmp,
            reason = "A balanced split uses integer division for the midpoint"
        )]
        let offset = if ratio == 0.5 {
            self.divider.span() / 2
        } else {
            layout::whole_units((ratio * f64::from(self.divider.span())).round())
        };
        offset.clamp(self.limits.0, self.limits.1)
    }

    fn accessible_offset(
        &self,
        action: AccessibleAction,
        data: Option<&ActionData>,
    ) -> Option<i32> {
        match action {
            AccessibleAction::Increment => {
                Some(self.step_offset(self.divider.first, SplitStep::Grow))
            }
            AccessibleAction::Decrement => {
                Some(self.step_offset(self.divider.first, SplitStep::Shrink))
            }
            AccessibleAction::SetValue => Some(self.offset_at_ratio(numeric_value(data)?)),
            _ => None,
        }
    }

    fn edge_offset(&self, tile: PaneBounds, edge: Direction, percent: PanePercent) -> Option<i32> {
        let divider = self.divider;
        let bounds = divider.bounds;
        if tile.left < bounds.left
            || tile.right > bounds.right
            || tile.top < bounds.top
            || tile.bottom > bounds.bottom
        {
            return None;
        }
        let (boundary, leading) = match (divider.axis, edge) {
            (SplitAxis::Horizontal, Direction::Left) => (tile.left - bounds.left, false),
            (SplitAxis::Horizontal, Direction::Right) => (tile.right - bounds.left, true),
            (SplitAxis::Vertical, Direction::Up) => (tile.top - bounds.top, false),
            (SplitAxis::Vertical, Direction::Down) => (tile.bottom - bounds.top, true),
            _ => return None,
        };
        if boundary != divider.offset {
            return None;
        }
        let placement = if leading {
            SplitPlacement::Before(divider.axis)
        } else {
            SplitPlacement::After(divider.axis)
        };
        Some(self.offset_at_ratio(f64::from(percent.first_child(placement))))
    }

    fn position(&self, point: Point<Pixels>) -> i32 {
        let delta = point - self.origin;
        let distance = match self.divider.axis {
            SplitAxis::Horizontal => delta.x,
            SplitAxis::Vertical => delta.y,
        };

        self.divider
            .offset
            .saturating_add(layout::whole_units(distance.round()))
            .clamp(self.limits.0, self.limits.1)
    }
}

fn divider_bar(divider: Divider) -> Div {
    let thickness = 6.;
    let area = divider.bounds;
    let offset = layout::logical_pixels(divider.offset);
    let bar = div().absolute();

    match divider.axis {
        SplitAxis::Horizontal => bar
            .left(px(
                layout::logical_pixels(area.left) + offset - thickness / 2.
            ))
            .top(px(layout::logical_pixels(area.top)))
            .w(px(thickness))
            .h(px(layout::logical_pixels(area.height()))),
        SplitAxis::Vertical => bar
            .left(px(layout::logical_pixels(area.left)))
            .top(px(
                layout::logical_pixels(area.top) + offset - thickness / 2.
            ))
            .w(px(layout::logical_pixels(area.width())))
            .h(px(thickness)),
    }
}

pub(super) fn cursor(style: Div, axis: SplitAxis) -> Div {
    match axis {
        SplitAxis::Horizontal => style.cursor_col_resize(),
        SplitAxis::Vertical => style.cursor_row_resize(),
    }
}
