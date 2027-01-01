use super::drag::PaneDrag;
use crate::components::feedback::Feedback;
use crate::components::navigation::PaneBounds;
use crate::layout::{self, Divider, Layout};
#[cfg(target_os = "macos")]
use crate::platform::macos;
use crate::window;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::accesskit::ActionData;
use gpui::prelude::*;
use gpui::{
    AccessibleAction, Div, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Orientation,
    Pixels, Point, Role, Size, Stateful, Window, div, px, size,
};
use kade_client::PaneId;
use kade_client::session::structure::Rejection;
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

fn split_drags(
    dividers: Vec<Divider>,
    minimum: impl Fn(PaneId) -> Size<i32>,
) -> impl DoubleEndedIterator<Item = SplitDrag> {
    let mut branches = Vec::new();
    let mut outer = None;
    let mut nested = Vec::with_capacity(dividers.len().saturating_sub(1));

    for (index, divider) in dividers.into_iter().enumerate().rev() {
        let mut branch = |id| {
            branches
                .pop_if(|(first, _)| *first == id)
                .map_or_else(|| minimum(id), |(_, extent)| extent)
        };
        let first = branch(divider.first);
        let second = branch(divider.second);

        let along = |extent: Size<i32>| match divider.axis {
            SplitAxis::Horizontal => extent.width,
            SplitAxis::Vertical => extent.height,
        };
        let leading = along(first);
        let trailing = along(second);

        let drag = if leading.saturating_add(trailing) > divider.span() {
            SplitDrag::new(
                divider,
                Point::default(),
                along(minimum(divider.first)),
                along(minimum(divider.second)),
            )
        } else {
            SplitDrag::new(divider, Point::default(), leading, trailing)
        };

        if index == 0 {
            outer = Some(drag);
            break;
        }

        let span = divider.minimum_split_span(leading, trailing);
        let extent = match divider.axis {
            SplitAxis::Horizontal => size(span, first.height.max(second.height)),
            SplitAxis::Vertical => size(first.width.max(second.width), span),
        };
        branches.push((divider.first, extent));
        nested.push(drag);
    }

    outer.into_iter().chain(nested.into_iter().rev())
}

fn keyboard_split(
    layout: &Layout,
    workspace: PaneBounds,
    adjustment: Adjustment,
    minimum: impl Fn(PaneId) -> Size<i32>,
) -> Option<(SplitDrag, i32)> {
    let focus = layout.focused()?;
    let (tile, dividers) = layout
        .layers(workspace, None, None)
        .into_iter()
        .find_map(|layer| {
            let tile = layer.tiles.into_iter().find(|tile| tile.id == focus)?;
            Some((tile.bounds(), layer.dividers))
        })?;
    split_drags(dividers, minimum).rev().find_map(|drag| {
        let offset = match adjustment {
            Adjustment::Step(step) => {
                if ![drag.divider.first, drag.divider.second].contains(&focus) {
                    return None;
                }
                drag.step_offset(focus, step)
            }
            Adjustment::Edge(edge, ratio) => drag.edge_offset(tile, edge, ratio)?,
        };
        Some((drag, offset))
    })
}

impl Desktop {
    fn minimum_pane_size(&self, id: PaneId) -> Size<i32> {
        let Some(pane) = self.workspace.blocks.terminals.get(&id) else {
            use crate::components::chrome::{self, metrics};
            return size(
                layout::whole_units(metrics::BUTTON * 5.),
                layout::whole_units(chrome::PANE_HEADER_HEIGHT * 3.),
            );
        };
        let insets = pane.terminal_insets;
        let metrics = &self.settings.terminal_metrics;

        size(
            layout::whole_units(
                metrics
                    .cell_width
                    .mul_add(20., insets.width)
                    .max(pane.minimum_title_width)
                    .ceil(),
            ),
            layout::whole_units(metrics.line_height.mul_add(5., insets.height).ceil()),
        )
    }

    pub(crate) fn balance_splits(&mut self) {
        if !self.workspace.layout().has_splits() {
            return;
        }
        if let Some(entry) = self.workspace.active_editor()
            && self.edit_layout(entry.id, LayoutEdit::Split(SplitResize::Balance))
        {
            self.workspace.save();
        }
    }

    pub(crate) fn adjust_split(&mut self, adjustment: Adjustment, w: &Window, cx: &Context<Self>) {
        let (width, height) = self.dims(w, cx);
        let bounds = PaneBounds::new(width, height);
        if let Some((drag, offset)) =
            keyboard_split(self.workspace.layout(), bounds, adjustment, |id| {
                self.minimum_pane_size(id)
            })
        {
            self.set_divider(drag, offset, cx);
        }
    }

    pub(super) fn split_handles(
        &self,
        mut body: Div,
        dividers: Vec<Divider>,
        cx: &Context<Self>,
    ) -> Div {
        if dividers.is_empty() {
            return body;
        }
        let editable = self.workspace.active_editor().is_some();

        for drag in split_drags(dividers, |id| self.minimum_pane_size(id)) {
            let divider = drag.divider;
            if !editable && self.workspace.terminal_divider(divider).is_some() {
                continue;
            }

            let first = self.workspace.block(divider.first).label();
            let second = self.workspace.block(divider.second).label();
            let span = f64::from(divider.span().max(1));
            let ratio = f64::from(divider.offset) / span;

            let handle = cursor(divider_bar(divider), divider.axis)
                .id(("split", divider.second.get()))
                .role(Role::Splitter)
                .aria_label(format!("Divider between {first} and {second}"))
                .aria_description(format!("{:.0}% toward {first}", 100. * ratio))
                .aria_orientation(match divider.axis {
                    SplitAxis::Horizontal => Orientation::Vertical,
                    SplitAxis::Vertical => Orientation::Horizontal,
                })
                .aria_numeric_value(ratio)
                .aria_numeric_value_step(SPLIT_STEP)
                .aria_min_numeric_value(f64::from(drag.limits.0) / span)
                .aria_max_numeric_value(f64::from(drag.limits.1) / span)
                .occlude()
                .on_drop(cx.listener(Self::drop_on_pane))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if app
                            .workspace
                            .resize_target(&mut app.feedback, divider)
                            .is_none()
                        {
                            cx.notify();
                            return;
                        }

                        app.grid.layout_frame = None;
                        app.input.drag.pane = Some(PaneDrag::Split(SplitDrag {
                            origin: event.position,
                            #[cfg(target_os = "macos")]
                            haptic_feedback: app.workspace.view.native_io(),
                            ..drag
                        }));
                        cx.notify();
                    }),
                );

            body = body.child(resize_actions(
                handle,
                cx,
                move |action, data| drag.accessible_offset(action, data),
                move |app, offset, cx| app.commit_split(drag, offset, cx),
            ));
        }

        body
    }

    fn set_divider(&mut self, drag: SplitDrag, offset: i32, cx: &Context<Self>) -> bool {
        if offset == drag.divider.offset {
            return true;
        }

        let (divider, hosted) = match self
            .workspace
            .resize_target(&mut self.feedback, drag.divider)
        {
            None => return false,
            Some(ResizeTarget::File) => {
                self.workspace
                    .layout_mut()
                    .resize_divider(drag.divider, offset);
                self.publish_files(self.workspace.tabs.current().id, cx);
                return true;
            }
            Some(ResizeTarget::Terminal { divider, hosted }) => (divider, hosted),
        };

        let HostedDivider { tab, first, second } = hosted;
        let edit = SplitResize::Divider {
            first,
            second,
            ratio: SplitRatio::at(offset, divider.span()),
        };
        if !self.edit_layout(tab, LayoutEdit::Split(edit)) {
            return false;
        }
        self.workspace.save();
        true
    }

    pub(super) fn commit_split(&mut self, drag: SplitDrag, offset: i32, cx: &mut Context<Self>) {
        if !self.set_divider(drag, offset, cx) || offset != drag.offset {
            self.fit_drag_terminals();
        }

        cx.notify();
    }
}

impl WorkspaceView {
    pub(super) fn terminal_divider(&self, mut divider: Divider) -> Option<Divider> {
        let peer = |id| {
            if self.blocks.terminals.contains_key(&id) {
                return Some(id);
            }
            let layout = self.layout();
            layout.nearest(id, |other| {
                self.blocks.terminals.contains_key(&other)
                    && layout.group(id) == layout.group(other)
            })
        };
        divider.first = peer(divider.first)?;
        divider.second = peer(divider.second)?;
        (divider.first != divider.second).then_some(divider)
    }

    fn resize_target(&self, feedback: &mut Feedback, source: Divider) -> Option<ResizeTarget> {
        let Some(divider) = self.terminal_divider(source) else {
            return Some(ResizeTarget::File);
        };

        let tab = self.active_editor()?;
        let first = self.blocks.terminals.get(&divider.first)?.process?;
        let second = self.blocks.terminals.get(&divider.second)?.process?;
        if !self.catalog.can_resize(tab.id, &first, &second) {
            feedback.defer(Rejection::Full.to_string());
            return None;
        }

        let hosted = HostedDivider {
            tab: tab.id,
            first,
            second,
        };
        Some(ResizeTarget::Terminal { divider, hosted })
    }
}

#[cfg(test)]
mod tests;
