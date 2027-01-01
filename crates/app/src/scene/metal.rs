//! Native frame measurements for a single isolated Mac scene.

use crate::platform::macos;
use crate::{frame_recorder, ui_trace};
use anyhow::Result;
use gpui::{App, Window};

/// Install tracing before the first window creates its drawable layer.
///
/// # Errors
/// Returns an error if the caller omitted the trace path or setup failed.
pub fn record(cx: &mut App) -> Result<()> {
    use anyhow::Context as _;

    let recorder = frame_recorder::open()?.context("set KADE_UI_TRACE before launch")?;
    frame_recorder::record(cx, recorder)
}

/// Apply the same layer settings as a normal terminal window.
pub fn configure(window: &Window) {
    macos::configure_metal(window);
}

/// Read the clock used for GPUI dispatch, GPU feedback and display ticks.
///
/// # Errors
/// Returns an error when the system clock is unavailable.
pub fn now() -> Result<u64> {
    ui_trace::monotonic_nanos()
}
