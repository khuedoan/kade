use super::drag::PaneDrag;
use crate::layout::{self, Divider, Layout};
#[cfg(target_os = "macos")]
use crate::platform::macos;
use gpui::prelude::*;
use gpui::{
    AccessibleAction, App, Div, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Orientation,
    Pixels, Point, Role, Size, Stateful, Window, div, px, size,
};
use kade_config::commands::{Direction, SplitStep};
use kade_protocol::{ProcessRef, WindowId};

use kade_protocol::api::window::{
    LayoutEdit, PanePercent, SplitAxis, SplitPlacement, SplitRatio, SplitResize,
};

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
    pub(super) const fn preview(self) -> Divider {
        let mut divider = self.divider;
        divider.offset = self.offset;
        divider
    }
}

pub(super) fn cursor(style: Div, axis: SplitAxis) -> Div {
    match axis {
        SplitAxis::Horizontal => style.cursor_col_resize(),
        SplitAxis::Vertical => style.cursor_row_resize(),
    }
}
