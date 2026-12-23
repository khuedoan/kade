//! Use GPUI's clock for both deadline decisions and wakeups. A simulated
//! refresh must advance the cursor, image, scrollbar and pane layout together.

use super::{Desktop, Frame, LayoutFrame};
use gpui::{App, BackgroundExecutor, Context, Global, Task, Window};
use std::time::{Duration, Instant};

struct Origin(Instant);

impl Global for Origin {}

pub(crate) struct PaneClock {
    executor: BackgroundExecutor,
    origin: Instant,
    wake: Option<(Instant, Task<()>)>,
}
