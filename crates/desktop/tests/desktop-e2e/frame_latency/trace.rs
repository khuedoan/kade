//! Read complete events from both recorder queues, including feedback after a flush.

use super::input::Input;
use super::ui_trace::Event;
use crate::fixture;
use anyhow::{Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Frames {
    pub clock: Option<u32>,
    pub markers: BTreeMap<u64, u32>,
    pub calls: BTreeMap<u64, Call>,
    pub submitted: BTreeMap<u64, u64>,
    pub feedback: BTreeMap<u64, Feedback>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Call {
    pub draw: Span,
    pub submit_end: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Feedback {
    Presented(Presentation),
    Discarded,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Presentation {
    pub at: u64,
    pub refresh: u32,
    pub sequence: u64,
    pub flags: u32,
}

#[derive(Default)]
pub(super) struct Trace {
    pub inputs: Vec<Input>,
    pub draws: Vec<Span>,
    pub frames: Frames,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Span {
    pub start: u64,
    pub end: u64,
}

impl Span {
    fn checked(start: u64, end: u64) -> Result<Self> {
        ensure!(start <= end, "Reversed trace interval {start}..{end}");
        Ok(Self { start, end })
    }

    pub(super) const fn duration(self) -> u64 {
        self.end - self.start
    }
}

pub(super) fn read(path: &Path, finish: u64) -> Result<Trace> {
    let started = Instant::now();

    fixture::wait("GPUI trace export", Duration::from_secs(2), || {
        let text = fs::read_to_string(path)?;
        let Some((complete, _)) = text.rsplit_once('\n') else {
            return Ok(None);
        };
        let Some(trace) = parse(complete, finish)? else {
            return Ok(None);
        };

        if trace.frames.clock.is_some()
            && started.elapsed() < Duration::from_millis(200)
            && trace
                .frames
                .submitted
                .range(..=finish)
                .any(|(start, _)| !trace.frames.feedback.contains_key(start))
        {
            return Ok(None);
        }
        Ok(Some(trace))
    })
}

pub(super) fn parse(complete: &str, finish: u64) -> Result<Option<Trace>> {
    let mut trace = Trace::default();
    let mut flushed = false;
    let mut ids = BTreeSet::new();
    let mut input_id = 0_u64;
    let frames = &mut trace.frames;

    for line in complete.lines() {
        match serde_json::from_str(line)? {
            Event::Input {
                id,
                start,
                end,
                kind,
                invalidated,
            } => {
                ensure!(
                    input_id.checked_add(1) == Some(id),
                    "Missing or duplicate dispatch after {input_id}, received {id}"
                );
                input_id = id;
                trace.inputs.push(Input {
                    id,
                    span: Span::checked(start, end)?,
                    kind,
                    invalidated,
                });
            }
            Event::Draw { start, end } => trace.draws.push(Span::checked(start, end)?),
            Event::Scene { id, at } => {
                ensure!(
                    id != 0 && ids.insert(id) && frames.markers.insert(at, id).is_none(),
                    "Ambiguous scene ID {id} at {at}"
                );
            }
            Event::Frame {
                draw_start,
                draw_end,
                submit_start,
                submit_end,
                ..
            } => {
                let draw = Span::checked(draw_start, draw_end)?;
                ensure!(
                    draw_end <= submit_start && submit_start <= submit_end,
                    "Invalid GPUI submit at {submit_start}"
                );
                ensure!(
                    frames
                        .calls
                        .insert(submit_start, Call { draw, submit_end })
                        .is_none(),
                    "Duplicate GPUI submit at {submit_start}"
                );
            }
            Event::Clock { id } => {
                ensure!(
                    frames.clock.replace(id).is_none(),
                    "Multiple Wayland clocks"
                );
            }
            Event::Submitted { start, end } => {
                ensure!(
                    start <= end && frames.submitted.insert(start, end).is_none(),
                    "Invalid or duplicate renderer submission {start}"
                );
            }
            Event::Presented {
                start,
                at,
                refresh,
                sequence,
                flags,
            } => {
                let feedback = Feedback::Presented(Presentation {
                    at,
                    refresh,
                    sequence,
                    flags,
                });
                ensure!(
                    frames.feedback.insert(start, feedback).is_none(),
                    "Duplicate feedback for {start}"
                );
            }
            Event::Discarded { start } => {
                ensure!(
                    frames.feedback.insert(start, Feedback::Discarded).is_none(),
                    "Duplicate feedback for {start}"
                );
            }
            Event::Flushed { through } => flushed |= through >= finish,
            Event::Lost { count } => bail!("GPUI dropped {count} trace events"),
        }
    }
    ensure!(
        trace.inputs.is_sorted_by_key(|input| input.span.start),
        "Dispatch timestamps out of order"
    );
    trace.draws.sort_unstable_by_key(|span| span.start);
    Ok(flushed.then_some(trace))
}
