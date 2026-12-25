//! Join a captured scene to the draw that painted its ID, the renderer call
//! inside GPUI's submit interval and the feedback for that exact Wayland commit.

use super::BUDGET_NS;
use super::input::Dispatch;
use super::probe::Sample;
use super::trace::{Feedback, Frames, Presentation, Span};
use nix::time::ClockId;

// wp_presentation_feedback.kind.vsync attests synchronization to vertical retrace.
const VSYNC: u32 = 1;

#[derive(Clone, Copy, Debug)]
pub(super) struct Scene {
    pub id: u32,
    pub draw: Span,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Receipt {
    pub scene: Scene,
    pub submitted: u64,
    pub presentation: Presentation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Budget {
    Within,
    Late,
    NoSubmission,
    Unverified,
}

#[derive(Debug)]
pub(super) struct Delivery {
    pub response: Result<Receipt, &'static str>,
    pub missed_refreshes: Result<u64, &'static str>,
    pub budget: Budget,
    pub deferred: usize,
    pub discarded: usize,
    pub pending: usize,
}

impl Frames {
    pub(super) fn scene(&self, submitted: u64) -> Option<Scene> {
        let (_, call) = self.calls.range(..=submitted).next_back()?;
        let end = *self.submitted.get(&submitted)?;
        if submitted <= call.submit_end && end > call.submit_end {
            return None;
        }

        let mut paints = self.markers.range(call.draw.start..=submitted);
        let (&at, &id) = paints.next()?;
        if at > call.draw.end || paints.next().is_some() {
            return None;
        }
        Some(Scene {
            id,
            draw: call.draw,
        })
    }

    pub(super) fn analyze(
        &self,
        sample: &Sample,
        dispatch: Result<Dispatch, &'static str>,
    ) -> Delivery {
        let window = sample.sent..=sample.finished;
        let submitted = self.submitted.range(window.clone());
        let mut discarded = 0;
        let mut pending = 0;
        for (start, _) in submitted {
            match self.feedback.get(start) {
                Some(Feedback::Discarded) => discarded += 1,
                Some(Feedback::Presented(_)) => {}
                None => pending += 1,
            }
        }

        let deferred = self
            .calls
            .range(window)
            .filter(|&(&start, call)| {
                self.submitted
                    .range(start..=call.submit_end)
                    .next()
                    .is_none()
            })
            .count();
        let response = dispatch.and_then(|event| self.receipt(sample, event.cause));
        let missed_refreshes = response.and_then(|receipt| self.misses(sample, receipt));
        let budget = self.budget(sample, response.ok());

        Delivery {
            response,
            missed_refreshes,
            budget,
            deferred,
            discarded,
            pending,
        }
    }

    fn budget(&self, sample: &Sample, response: Option<Receipt>) -> Budget {
        let cutoff = sample.sent.saturating_add(BUDGET_NS);
        let commits = self.submitted.range(sample.sent..=cutoff);
        if sample.finished >= cutoff && commits.clone().next().is_none() {
            return Budget::NoSubmission;
        }

        let Some(receipt) = response else {
            return Budget::Unverified;
        };
        if receipt.presentation.at <= cutoff {
            return Budget::Within;
        }

        for (&start, _) in commits {
            match self.feedback.get(&start) {
                Some(Feedback::Discarded) => {}
                Some(Feedback::Presented(p)) if p.at > cutoff => {}
                Some(Feedback::Presented(p))
                    if p.at >= start && self.captured_before_change(sample, start) => {}
                _ => return Budget::Unverified,
            }
        }
        Budget::Late
    }

    fn captured_before_change(&self, sample: &Sample, submitted: u64) -> bool {
        self.scene(submitted).is_some_and(|scene| {
            sample
                .captures
                .iter()
                .any(|c| !c.expected && c.at >= submitted && c.scene == Some(scene.id))
        })
    }

    fn receipt(&self, sample: &Sample, cause: u64) -> Result<Receipt, &'static str> {
        let capture = sample
            .captures
            .last()
            .filter(|c| c.expected)
            .ok_or("no expected pixels")?;
        let id = capture.scene.ok_or("unreadable response marker")?;
        if sample
            .captures
            .iter()
            .any(|c| !c.expected && c.scene == Some(id))
        {
            return Err("same scene had conflicting pixels");
        }
        let clock = self.clock.ok_or("presentation feedback unavailable")?;
        if i64::from(clock) != i64::from(ClockId::CLOCK_MONOTONIC.as_raw()) {
            return Err("incompatible presentation clock");
        }

        for (&submitted, _) in self.submitted.range(cause..=sample.finished) {
            let Some(scene) = self.scene(submitted).filter(|scene| scene.id == id) else {
                continue;
            };
            // Screencopy can finish before presentation, but the renderer
            // must have started submitting the marked scene by capture time.
            if submitted > capture.at {
                return Err("capture precedes submission");
            }
            if scene.draw.start < cause {
                return Err("response scene predates its input");
            }
            match self.feedback.get(&submitted) {
                None => return Err("missing feedback for the captured scene"),
                Some(Feedback::Discarded) => {}
                Some(Feedback::Presented(presentation)) => {
                    if !(submitted..=sample.finished).contains(&presentation.at) {
                        return Err("presentation outside the observation window");
                    }
                    return Ok(Receipt {
                        scene,
                        submitted,
                        presentation: *presentation,
                    });
                }
            }
        }
        Err("no presented submission for the captured scene")
    }

    fn misses(&self, sample: &Sample, receipt: Receipt) -> Result<u64, &'static str> {
        if sample.captures.iter().any(|c| c.scene.is_none()) {
            return Err("capture gap");
        }

        // wp_presentation.refresh only predicts the next interval. Require the
        // real counter on both sides of injection and proof for every step.
        let mut next = receipt.presentation;
        if next.sequence == 0 {
            return Err("no refresh counter");
        }
        let mut missed = 0;

        for (&start, _) in self.submitted.range(..receipt.submitted).rev() {
            let prior = match self.feedback.get(&start) {
                None => return Err("feedback gap"),
                Some(Feedback::Discarded) => continue,
                Some(Feedback::Presented(p)) => *p,
            };
            if prior.at < start
                || prior.at >= next.at
                || prior.sequence == 0
                || prior.sequence.checked_add(1) != Some(next.sequence)
            {
                return Err("refresh sequence gap");
            }

            if prior.flags & VSYNC == 0 || next.flags & VSYNC == 0 {
                return Err("presentation not synchronized to refresh");
            }
            if prior.at <= sample.sent {
                return Ok(missed);
            }
            if !self.captured_before_change(sample, start) {
                return Err("uncaptured earlier presentation");
            }

            missed += 1;
            next = prior;
        }
        Err("missing refresh before injection")
    }
}
