//! The shell waits for a request before it emits 17 green cells. A GPUI
//! submission or an unrelated presentation cannot satisfy this check.

use crate::ui_trace::Event;
use crate::ui_trace::metal::{Feedback, Outcome};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Expected {
    Visible,
    AfterDeferral,
}

struct Submission {
    start: u64,
    commit: u64,
}

#[derive(Default, Eq, PartialEq)]
struct MissingTimes {
    presentation: usize,
    gpu_start: usize,
    gpu_end: usize,
}

#[derive(Default)]
struct Samples {
    paints: BTreeMap<u32, u64>,
    deferred: BTreeSet<u64>,
    submissions: BTreeMap<u64, Submission>,
    targets: BTreeMap<u64, u32>,
    presented: BTreeMap<u64, u64>,
    inputs: BTreeSet<u64>,
    through: u64,

    completed: usize,
    skipped: usize,
    missing: MissingTimes,
}

impl Samples {
    fn read(path: &Path) -> Result<Self> {
        let mut samples = Self::default();
        let bytes = fs::read(path)?;
        for line in bytes
            .split_inclusive(|b| *b == b'\n')
            .filter(|line| line.ends_with(b"\n"))
        {
            samples.add(serde_json::from_slice(line)?)?;
        }

        Ok(samples)
    }

    fn add(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Lost { count } => ensure!(count == 0, "lost {count} GPUI records"),
            Event::Flushed { through } => self.through = through,
            Event::Scene { id, at } => {
                self.paints.insert(id, at);
            }
            Event::Input { start, .. } => {
                self.inputs.insert(start);
            }
            Event::Metal(Feedback::Attempt {
                id,
                start,
                ready,
                end,
                outcome,
            }) => match outcome {
                Outcome::Submitted { commit, .. } => {
                    ensure!(
                        ready.is_some_and(|at| start <= at && at <= commit) && commit <= end,
                        "submission {id} has invalid CPU times \
                         (start {start}, ready {ready:?}, commit {commit}, end {end})"
                    );
                    self.submissions.insert(id, Submission { start, commit });
                }
                Outcome::Deferred => {
                    self.deferred.insert(start);
                }
                Outcome::Discarded => {}
            },
            Event::Metal(Feedback::Completed {
                id,
                success,
                scene,
                probe,
                gpu_start,
                gpu_end,
                ..
            }) => {
                self.completed += 1;
                self.missing.gpu_start += usize::from(gpu_start.is_none());
                self.missing.gpu_end += usize::from(gpu_end.is_none());
                if success
                    && let Some(scene) = scene
                    && probe.is_some_and(|region| region.matches >= 500)
                {
                    self.targets.insert(id, scene);
                }
            }
            Event::Metal(Feedback::Skipped { .. }) => self.skipped += 1,
            Event::Metal(Feedback::Presented { id, at, .. }) => match at {
                Some(shown) => {
                    self.presented.insert(id, shown);
                }
                None => self.missing.presentation += 1,
            },
            _ => {}
        }

        Ok(())
    }

    fn confirmed(&self, request: u64, expected: Expected) -> bool {
        if request == 0 {
            return self.submissions.values().any(|s| s.commit <= self.through);
        }

        self.targets.iter().any(|(id, scene)| {
            let (Some(&paint), Some(submission), Some(&shown)) = (
                self.paints.get(scene),
                self.submissions.get(id),
                self.presented.get(id),
            ) else {
                return false;
            };
            let start = submission.start;

            if !(request <= paint
                && paint <= start
                && submission.commit <= shown
                && shown <= self.through)
            {
                return false;
            }

            match expected {
                Expected::Visible => true,
                Expected::AfterDeferral => {
                    let deferred = self.deferred.range(paint..start).next().is_some();
                    let repainted = self.paints.values().any(|at| paint < *at && *at <= start);
                    let input = self.inputs.range(request..=start).next().is_some();
                    deferred && !repainted && !input
                }
            }
        })
    }

    fn summary(&self) -> String {
        format!(
            "Metal trace through {} ns, {} paints, {} inputs, {} deferred, {} submitted, \
             {} completed, {} target frames, {} presented, {} skipped. \
             Missing timestamps (presentation {}, GPU start {}, GPU end {}).",
            self.through,
            self.paints.len(),
            self.inputs.len(),
            self.deferred.len(),
            self.submissions.len(),
            self.completed,
            self.targets.len(),
            self.presented.len(),
            self.skipped,
            self.missing.presentation,
            self.missing.gpu_start,
            self.missing.gpu_end,
        )
    }
}

pub(crate) fn confirmed(path: &Path, request: u64, expected: Expected) -> Result<bool> {
    let samples = Samples::read(path)?;
    let confirmed = samples.confirmed(request, expected);
    if confirmed && request != 0 && samples.missing != MissingTimes::default() {
        eprintln!("{}", samples.summary());
    }

    Ok(confirmed)
}

pub(crate) fn diagnostics(path: &Path) -> String {
    match Samples::read(path) {
        Ok(samples) => samples.summary(),
        Err(error) => format!(
            "Could not read the Metal trace at {} ({error:#})",
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Samples {
        let mut samples = Samples::default();
        samples.paints.insert(3, 20);
        samples.submissions.insert(
            8,
            Submission {
                start: 30,
                commit: 33,
            },
        );
        samples.targets.insert(8, 3);
        samples.presented.insert(8, 35);
        samples.through = 36;
        samples
    }

    #[test]
    fn presentation_must_match_the_target_and_follow_its_commit() {
        let mut samples = sample();
        assert!(samples.confirmed(15, Expected::Visible));
        assert!(!samples.confirmed(21, Expected::Visible));

        samples.presented.remove(&8);
        samples.presented.insert(7, 35);
        assert!(!samples.confirmed(15, Expected::Visible));

        samples.presented.insert(8, 31);
        assert!(!samples.confirmed(15, Expected::Visible));
    }

    #[test]
    fn deferred_delivery_requires_a_complete_input_journal() -> Result<()> {
        let mut samples = sample();
        assert!(!samples.confirmed(15, Expected::AfterDeferral));

        samples.deferred.insert(25);
        samples.through = 0;
        assert!(!samples.confirmed(15, Expected::AfterDeferral));

        samples.add(Event::Flushed { through: 34 })?;
        assert!(!samples.confirmed(15, Expected::AfterDeferral));
        samples.add(Event::Flushed { through: 36 })?;
        assert!(samples.confirmed(15, Expected::AfterDeferral));

        samples.add(Event::Input {
            id: 1,
            start: 27,
            end: 28,
            kind: "key_down".into(),
            invalidated: false,
        })?;
        assert!(!samples.confirmed(15, Expected::AfterDeferral));
        Ok(())
    }

    #[test]
    fn input_before_the_first_paint_can_wake_the_display_link() {
        let mut samples = sample();
        samples.deferred.insert(25);
        samples.inputs.insert(14);
        assert!(samples.confirmed(15, Expected::AfterDeferral));

        samples.inputs.insert(17);
        assert!(!samples.confirmed(15, Expected::AfterDeferral));
    }

    #[test]
    fn a_new_paint_cannot_prove_the_original_scene_was_retried() {
        let mut samples = sample();
        samples.deferred.insert(25);
        samples.paints.insert(4, 26);
        assert!(!samples.confirmed(15, Expected::AfterDeferral));
    }

    #[test]
    fn missing_timestamps_are_distinct_from_skipped_drawables() -> Result<()> {
        let mut samples = sample();
        samples.presented.clear();
        samples.add(Event::Metal(Feedback::Presented {
            id: 8,
            at: None,
            callback: 39,
        }))?;
        samples.add(Event::Metal(Feedback::Skipped {
            id: 9,
            callback: 43,
        }))?;
        assert!(!samples.confirmed(15, Expected::Visible));
        assert_eq!(samples.missing.presentation, 1);
        assert_eq!(samples.skipped, 1);
        Ok(())
    }
}
