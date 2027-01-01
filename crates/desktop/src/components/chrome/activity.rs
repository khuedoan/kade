use super::metrics;
use gpui::prelude::*;
use gpui::{
    Div, Easing, Svg, TimedTransformation, Transformation, div, px, radians, rgb, size, svg,
};
use kade_config::theme::Ui;
use std::f32::consts::FRAC_PI_2;
use std::time::Duration;

/// Visual state of a pane or tab with program activity.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ActivityIndicator {
    /// RGB color for the activity state.
    pub(crate) color: u32,
    /// Whether the indicator pulses while visible.
    pub(crate) animated: bool,
}

impl ActivityIndicator {
    /// Create a small status mark with the configured pulse.
    #[must_use]
    pub(crate) fn dot(self) -> Div {
        let mark = div().size(px(metrics::ACTIVITY_DOT)).flex_shrink_0();
        if !self.animated {
            return mark.rounded_full().bg(rgb(self.color));
        }

        // The Lucide dot spans 4 of 24 units. Keep three grid steps on each
        // side so the center stays on the same pixel at fractional scales.
        let inset = 3. * metrics::STEP;
        let side = inset + metrics::ACTIVITY_DOT + inset;
        let scale = 6. * metrics::ACTIVITY_DOT / side;
        let pose = Transformation::scale(size(scale, scale));
        let dot = svg()
            .path("dot")
            .size(px(side))
            .flex_shrink_0()
            .text_color(rgb(self.color))
            .with_timed_transformation(pulse(pose));

        mark.flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .child(dot)
    }
}

/// Point down at the tab menu. Pulse when another tab needs attention.
#[must_use]
pub(crate) fn tab_chevron(ui: Ui, attention: Option<ActivityIndicator>) -> Svg {
    let chevron = svg()
        .path("chevron-right")
        .size(px(metrics::ICON - metrics::STEP))
        .flex_shrink_0()
        .text_color(rgb(attention.map_or(ui.muted, |indicator| indicator.color)));
    let down = Transformation::rotate(radians(FRAC_PI_2));
    if attention.is_some_and(|indicator| indicator.animated) {
        chevron.with_timed_transformation(pulse(down))
    } else {
        chevron.with_transformation(down)
    }
}

fn pulse(pose: Transformation) -> TimedTransformation {
    TimedTransformation::new(Duration::from_millis(1200))
        .from(pose)
        .to(pose.with_alpha(0.4))
        .alternate()
        .with_alpha_easing(Easing::EaseInOut)
        .with_max_fps(12.)
}
