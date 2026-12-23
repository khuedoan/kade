use crate::components::chrome::metrics;
use gpui::prelude::*;

pub(crate) const FOCUS_CONTROLS_WIDTH: f32 =
    metrics::HEADER_CENTER + metrics::BUTTON_PITCH + metrics::HEADER_CENTER;

const TOOLBAR_PADDING: f32 = metrics::BUTTON_INSET;
