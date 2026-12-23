//! One timer for the visible list. The window drops it with the sidebar.

use crate::window;
use gpui::{App, Context, Task, Window};
use std::time::{Duration, Instant};

pub(super) struct Age {
    pub(super) text: String,
    pub(super) next: Instant,
}

impl Age {
    pub(super) fn at(changed: Instant, now: Instant) -> Self {
        const MINUTE: u64 = 60;
        const HOUR: u64 = 60 * MINUTE;
        const DAY: u64 = 24 * HOUR;

        let elapsed = now.saturating_duration_since(changed).as_secs();
        let (step, suffix) = match elapsed {
            0..HOUR => (MINUTE, "m"),
            HOUR..DAY => (HOUR, "h"),
            _ => (DAY, "d"),
        };

        let count = elapsed / step;
        let text = if count == 0 {
            "now".to_owned()
        } else {
            format!("{count}{suffix}")
        };

        Self {
            text,
            next: changed + Duration::from_secs((count + 1) * step),
        }
    }
}

struct Wake {
    deadline: Instant,
    _timer: Task<()>,
}

impl Wake {
    fn new(deadline: Instant, cx: &Context<Self>) -> Self {
        let clock = cx.background_executor();
        let timer = clock.timer(deadline.saturating_duration_since(clock.now()));
        let task = cx.spawn(async move |view, cx| {
            timer.await;
            window::update_if_alive(&view, cx, |_, cx| cx.notify());
        });

        Self {
            deadline,
            _timer: task,
        }
    }
}

pub(super) fn refresh_at(deadline: Instant, window: &mut Window, cx: &mut App) {
    let wake = window.use_state(cx, |_, cx| Wake::new(deadline, cx));
    if wake.read(cx).deadline != deadline {
        wake.update(cx, |wake, cx| *wake = Wake::new(deadline, cx));
    }
}
