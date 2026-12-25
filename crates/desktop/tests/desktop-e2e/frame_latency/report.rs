//! Report CPU work, compositor capture and actual presentation separately.

use super::BUDGET_NS;
use super::input::{Dispatch, Trigger};
use super::presentation::{Budget, Delivery};
use super::probe::Sample;
use super::trace::{Feedback, Span, Trace};
use anyhow::{Result, ensure};
use std::time::Duration;

pub(super) struct Action {
    pub name: String,
    pub trigger: Trigger,
    pub samples: Vec<Sample>,
}

impl Trace {
    pub(super) fn print(&self, action: &Action) -> Result<()> {
        let mut summary = Summary::default();
        let mut invalid = Vec::new();
        for (index, sample) in action.samples.iter().enumerate() {
            let label = format!("{} sample {}", action.name, index + 1);
            if let Err(reason) = self.describe(&label, action.trigger, sample, &mut summary) {
                invalid.push(format!("{label}: {reason}"));
            }
        }

        summary.print(&action.name, action.samples.len());
        ensure!(invalid.is_empty(), "{}", invalid.join("\n"));
        Ok(())
    }

    pub(super) fn failure(&self, name: &str, trigger: Trigger, sample: &Sample) {
        let mut summary = Summary::default();
        if let Err(reason) = self.describe(name, trigger, sample, &mut summary) {
            println!("{name} · {reason}");
        }
        summary.print(name, 1);
    }

    fn describe(
        &self,
        label: &str,
        trigger: Trigger,
        sample: &Sample,
        summary: &mut Summary,
    ) -> Result<(), &'static str> {
        let start = self
            .inputs
            .partition_point(|input| input.span.start < sample.sent);
        let end = self
            .inputs
            .partition_point(|input| input.span.start <= sample.finished);
        let inputs = &self.inputs[start..end];
        let dispatch = trigger.dispatch(sample.sent, inputs, &self.draws);

        let delivery = self.frames.analyze(sample, dispatch);
        summary.record(&delivery);
        println!(
            "{label} · {} · injected {} ns · {trigger:?}",
            trigger.scope(),
            sample.sent
        );
        for event in inputs {
            println!(
                "{label} · dispatch {} · {} {:.3}..{:.3} ms · invalidated {}",
                event.id,
                event.kind,
                ms(event.span.start - sample.sent),
                ms(event.span.end - sample.sent),
                event.invalidated
            );
        }

        for capture in &sample.captures {
            println!(
                "{label} · captured {:.3} ms · scene {:?} · expected {}",
                ms(capture.at - sample.sent),
                capture.scene,
                capture.expected
            );
        }
        self.print_submissions(label, sample);
        if let Ok(Dispatch { id: Some(id), .. }) = dispatch {
            println!("{label} · effect requires dispatch {id}");
        }
        match delivery.response {
            Ok(receipt) => {
                println!(
                    "{label} · matched scene {} · draw {:.3}..{:.3} ms · submission {} ns · input to presentation {:.3} ms",
                    receipt.scene.id,
                    ms(receipt.scene.draw.start - sample.sent),
                    ms(receipt.scene.draw.end - sample.sent),
                    receipt.submitted,
                    ms(receipt.presentation.at - sample.sent)
                );
            }
            Err(reason) => println!("{label} · presentation unverified · {reason}"),
        }
        match delivery.missed_refreshes {
            Ok(misses) => println!("{label} · missed refreshes {misses}"),
            Err(reason) => println!("{label} · refresh unverified · {reason}"),
        }

        let capture = sample
            .captures
            .last()
            .filter(|c| c.expected)
            .ok_or("no expected pixels")?;
        let elapsed = capture.at - sample.sent;
        summary.captures.push(elapsed);
        let begin = self.draws.partition_point(|span| span.start < sample.sent);
        let draws = self.draws[begin..]
            .iter()
            .take_while(|span| span.start <= capture.at)
            .filter(|span| span.end <= capture.at);
        let peak = draws
            .copied()
            .map(Span::duration)
            .max()
            .ok_or("no GPUI draw event")?;
        summary.peaks.push(peak);
        let total = inputs.iter().map(|event| event.span.duration()).sum();
        let dispatch = dispatch?;
        summary.combined_motion += dispatch.combined_motion;

        println!(
            "{label} · peak draw {:.3} ms · input dispatch {:.3} ms · merged motion {} · input to capture {:.3} ms",
            ms(peak),
            ms(total),
            dispatch.combined_motion,
            ms(elapsed)
        );
        Ok(())
    }

    fn print_submissions(&self, label: &str, sample: &Sample) {
        for (&start, &end) in self.frames.submitted.range(sample.sent..=sample.finished) {
            let scene = self.frames.scene(start).map(|scene| scene.id);
            let feedback = match self.frames.feedback.get(&start) {
                Some(Feedback::Presented(p)) => format!(
                    "presented {} ns · refresh {} ns · sequence {} · flags {:#x}",
                    p.at, p.refresh, p.sequence, p.flags
                ),
                Some(Feedback::Discarded) => String::from("discarded"),
                None => String::from("feedback missing"),
            };
            println!(
                "{label} · renderer {:.3}..{:.3} ms · submission {start} ns · scene {scene:?} · {feedback}",
                ms(start - sample.sent),
                ms(end - sample.sent)
            );
        }
    }
}

#[derive(Default)]
struct Summary {
    peaks: Vec<u64>,
    captures: Vec<u64>,
    presentations: usize,
    next: usize,
    late: usize,
    missed_refreshes: u64,
    budget_misses: usize,
    unknown_budget: usize,
    no_submit: usize,
    deferred: usize,
    discarded: usize,
    pending: usize,
    combined_motion: usize,
}

impl Summary {
    fn record(&mut self, delivery: &Delivery) {
        self.presentations += usize::from(delivery.response.is_ok());
        if let Ok(count) = delivery.missed_refreshes {
            self.next += usize::from(count == 0);
            self.late += usize::from(count > 0);
            self.missed_refreshes += count;
        }
        match delivery.budget {
            Budget::Within => {}
            Budget::Late => self.budget_misses += 1,
            Budget::NoSubmission => {
                self.no_submit += 1;
                self.budget_misses += 1;
            }
            Budget::Unverified => self.unknown_budget += 1,
        }
        self.deferred += delivery.deferred;
        self.discarded += delivery.discarded;
        self.pending += delivery.pending;
    }

    fn print(&mut self, name: &str, count: usize) {
        println!(
            "{name} · presentation matches {}/{} · next refresh {} · late {} · missed refreshes {} · refresh unverified {}",
            self.presentations,
            count,
            self.next,
            self.late,
            self.missed_refreshes,
            count - self.next - self.late
        );
        println!(
            "{name} · {:.3} ms response budget misses {} · no submission by budget {} · budget unverified {} · missing effect {}",
            ms(BUDGET_NS),
            self.budget_misses,
            self.no_submit,
            self.unknown_budget,
            count - self.captures.len()
        );
        println!(
            "{name} · deferred {} · discarded {} · missing feedback {} · merged motion {}",
            self.deferred, self.discarded, self.pending, self.combined_motion
        );
        println!(
            "{name} · {}/{} peak draws within {:.3} ms",
            self.peaks.iter().filter(|&&peak| peak <= BUDGET_NS).count(),
            count,
            ms(BUDGET_NS)
        );
        percentiles(name, "peak draw", &mut self.peaks);
        percentiles(name, "input to capture", &mut self.captures);
    }
}

fn percentiles(name: &str, metric: &str, values: &mut [u64]) {
    if values.is_empty() {
        return;
    }
    values.sort_unstable();
    let percentile = |p: usize| ms(values[(p * values.len()).div_ceil(100) - 1]);
    println!(
        "{name} · {metric} p50 {:.3} ms · p95 {:.3} ms · p99 {:.3} ms · max {:.3} ms",
        percentile(50),
        percentile(95),
        percentile(99),
        percentile(100)
    );
}

fn ms(nanos: u64) -> f64 {
    Duration::from_nanos(nanos).as_secs_f64() * 1000.
}
