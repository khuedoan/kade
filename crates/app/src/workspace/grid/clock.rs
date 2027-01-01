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

impl PaneClock {
    pub(crate) fn new(cx: &mut App) -> Self {
        let executor = cx.background_executor().clone();
        if !cx.has_global::<Origin>() {
            cx.set_global(Origin(executor.now()));
        }

        Self {
            executor,
            origin: cx.global::<Origin>().0,
            wake: None,
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.wake = None;
    }

    pub(super) fn now(&self) -> Instant {
        self.executor.now()
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        Frame::millis(self.now().saturating_duration_since(self.origin))
    }

    pub(crate) fn frame(&self, window_active: bool) -> Frame {
        Frame::new(self.elapsed_ms(), window_active)
    }

    fn animation(&self, frame: &Frame) -> Option<Instant> {
        frame
            .next_ms
            .and_then(|ms| self.origin.checked_add(Duration::from_millis(ms)))
    }

    pub(super) fn schedule(
        &mut self,
        frame: &Frame,
        layout: Option<&LayoutFrame>,
        window: &Window,
        cx: &Context<Desktop>,
    ) {
        if frame.animating {
            window.request_animation_frame();
        }

        let layout = layout.map(|frame| frame.deadline);
        let Some(requested) = self.animation(frame).or(layout) else {
            self.cancel();
            return;
        };

        self.wake_at(requested, layout, cx);
    }

    pub(super) fn preview(
        &mut self,
        frame: &Frame,
        layout: Option<&LayoutFrame>,
        cx: &Context<Desktop>,
    ) {
        if let Some(requested) = self.animation(frame) {
            self.wake_at(requested, layout.map(|frame| frame.deadline), cx);
        }
    }

    fn wake_at(&mut self, requested: Instant, layout: Option<Instant>, cx: &Context<Desktop>) {
        let now = self.now();
        let deadline = timer_deadline(now, requested, layout);
        if self
            .wake
            .as_ref()
            .is_some_and(|(scheduled, _)| *scheduled <= deadline)
        {
            return;
        }

        let timer = self.executor.timer(deadline.saturating_duration_since(now));
        let task = Desktop::on_ready(cx, timer, |app, (), cx| {
            app.grid.pane_clock.wake = None;
            cx.notify();
        });
        self.wake = Some((deadline, task));
    }
}

pub(super) fn timer_deadline(now: Instant, requested: Instant, layout: Option<Instant>) -> Instant {
    let animation = requested.max(now + Duration::from_millis(16));
    layout.map_or(animation, |deadline| deadline.min(animation))
}

#[cfg(test)]
mod tests {
    use super::timer_deadline;
    use std::time::{Duration, Instant};

    #[test]
    fn animation_throttling_does_not_postpone_a_silent_editor() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let deadline = Some(at(20));

        assert_eq!(timer_deadline(at(12), at(13), None), at(28));
        assert_eq!(timer_deadline(at(12), at(13), deadline), at(20));
        assert_eq!(timer_deadline(at(12), at(500), deadline), at(20));
        assert_eq!(timer_deadline(at(0), at(17), deadline), at(17));
    }
}
