use super::{Cell, Header};
use crate::components::chrome::metrics;
use gpui::prelude::*;
use gpui::{Div, FontWeight, MouseButton, Role, Stateful, div, px, rgb};

const FIND_INSET: f32 = 2. * metrics::STEP;
const MAX_WIDTH: f32 = 350.;

const MIN_INLINE: f32 = 180.;

pub(super) enum Bar {
    Inline(Div),
    Floating(Div),
}

#[derive(Clone, Copy)]
enum Controls {
    None,
    Window,
    FocusMode,
}

struct FloatingBounds {
    left: f32,
    width: f32,
}

struct Notice {
    full: String,
    compact: String,
}
