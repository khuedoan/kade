//! Keep marked text and the platform input handler live over a reused terminal.

use crate::blocks::terminal::ime::Handler;
use crate::components::{Metrics, ime};
use crate::theme::Ui;
use gpui::{App, Bounds, ContentMask, Context, FocusHandle, Pixels, SharedString, Window, px};
use std::ops::Range;

pub(super) struct TextInput {
    handler: Handler,
    focus: FocusHandle,
    ui: Ui,
    metrics: Metrics,
    preedit: Option<(SharedString, Range<usize>)>,
}
