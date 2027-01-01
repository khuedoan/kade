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

#[cfg(test)]
mod tests {
    use super::Age;
    use std::time::{Duration, Instant};

    #[cfg(feature = "visual-tests")]
    #[gpui::test]
    fn an_idle_age_notifies_once_at_its_deadline(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use std::cell::Cell;
        use std::rc::Rc;

        let clock = cx.executor();
        let now = clock.now();
        let first = Age::at(now, now);
        let wake = cx.new(|cx| super::Wake::new(first.next, cx));

        let notifications = Rc::new(Cell::new(0));
        let count = Rc::clone(&notifications);
        let _observer = cx.update(|app| app.observe(&wake, move |_, _| count.set(count.get() + 1)));

        for (seconds, expected) in [(59, 0), (1, 1), (1, 1)] {
            clock.advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
            assert_eq!(notifications.get(), expected);
        }
    }

    #[test]
    fn ages_change_at_the_boundary_relative_to_the_observed_report() {
        let changed = Instant::now();

        for (seconds, text, next) in [
            (0, "now", 60),
            (59, "now", 60),
            (60, "1m", 120),
            (3599, "59m", 3600),
            (3600, "1h", 7200),
            (86_399, "23h", 86_400),
            (86_400, "1d", 172_800),
        ] {
            let age = Age::at(changed, changed + Duration::from_secs(seconds));
            assert_eq!(age.text, text);
            assert_eq!(age.next, changed + Duration::from_secs(next));
        }
    }
}
