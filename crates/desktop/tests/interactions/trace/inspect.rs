//! Match clock ticks and input IDs before accepting a visual response.

mod evidence;

use super::super::catalog::{Action, Case, Contract, Gesture, Motion, Region, Route};
use super::scene::{DividerTarget, View};
use super::{
    Capture, Defect, Evidence, Frame, Gap, Input, Issue, Measurements, Presentation, Problem,
    Scene, Trace, Workload,
};
use std::collections::HashSet;

pub(crate) fn inspect(case: &Case, trace: &Trace) -> Result<Measurements, Problem> {
    let contract = case.contract;
    let schedule = Schedule::read(trace)?;
    let baseline = reference(&trace.before, 0)?;
    let reply = schedule.result(contract, trace, &baseline);
    let result = reply.as_ref().ok().copied().flatten();
    let local = contract.response.first().map(|_| schedule.first);
    let settled = reference(&trace.frames[schedule.settled].expected, schedule.settled)?;

    let mut divider: Option<View<'_>> = None;
    let mut screen = Screen {
        trace,
        case,
        displayed: &trace.before,
        first_presented: None,
    };
    for (index, frame) in trace.frames.iter().enumerate() {
        let expected = reference(&frame.expected, index)?;
        if !baseline.allows(&expected, contract)
            || divider
                .as_ref()
                .is_some_and(|target| !expected.same_geometry(target, Region::Divider))
            || index > schedule.settled && !stable(&expected, &settled, contract, trace.workload)
        {
            return Err(gap(index, Gap::InvalidReference));
        }

        if Some(index) == local {
            check_drag_target(case, trace, &baseline, &expected, index)?;
        }

        let response_due = Some(index) == local || Some(index) == result;
        let actual = screen.show(index, response_due)?;
        if Some(index) == local {
            let changed = visible(contract, &baseline, &expected, result == local);
            if !changed {
                return Err(gap(index, Gap::InvalidReference));
            }
            if !visible(contract, &baseline, &actual, result == local) {
                return Err(failed(index, Defect::Late));
            }
        }

        if local.is_none()
            && reply.is_ok()
            && result.is_none_or(|reply| index < reply)
            && frame.capture.caused_by(&trace.inputs)
            && baseline.compare(&actual).is_err()
        {
            return Err(failed(index, Defect::UnexpectedPaint));
        }

        expected
            .compare(&actual)
            .map_err(|error| failed(index, error))?;

        if index == schedule.first
            && contract
                .response
                .first()
                .is_some_and(|change| change.region == Region::Divider)
        {
            divider = Some(expected);
        }
    }

    Ok(Measurements {
        evidence: trace.evidence,
        first_local_at: local.map(|index| trace.frames[index].at),
        first_presented: screen.first_presented,
        result_at: reply?.map(|index| trace.frames[index].at),
    })
}

struct Screen<'trace> {
    trace: &'trace Trace,
    case: &'trace Case,
    displayed: &'trace Scene,
    first_presented: Option<Presentation>,
}

impl<'trace> Screen<'trace> {
    fn show(&mut self, index: usize, response_due: bool) -> Result<View<'trace>, Problem> {
        let frame = &self.trace.frames[index];
        let scene = match &frame.capture {
            Capture::Missing => return Err(gap(index, Gap::Capture)),
            Capture::Held if response_due => return Err(failed(index, Defect::Late)),
            Capture::Held => self.displayed,
            Capture::Image {
                input_ids,
                observed,
                presented,
            } => {
                let event = presentation(self.trace, frame, *presented, index)?;
                if response_due {
                    self.confirm(index, input_ids, event)?;
                }

                if frame.sequence.is_some() {
                    self.displayed = observed;
                }
                observed
            }
        };

        View::try_new(scene).map_err(|error| failed(index, error))
    }

    fn confirm(
        &mut self,
        index: usize,
        input_ids: &[u64],
        event: Option<Presentation>,
    ) -> Result<(), Problem> {
        let Some(last) = self.trace.inputs.last() else {
            return Err(gap(index, Gap::Input));
        };
        if input_ids.is_empty() {
            return Err(gap(index, Gap::Input));
        }
        if self.trace.frames[index].at < last.end {
            return Err(failed(index, Defect::Late));
        }
        if event.is_some_and(|presented| presented.start < last.end)
            || !matches_inputs(self.trace, input_ids, self.case)
        {
            return Err(failed(index, Defect::WrongInput));
        }

        self.first_presented = self.first_presented.or(event);
        Ok(())
    }
}

impl Capture {
    fn caused_by(&self, inputs: &[Input]) -> bool {
        match self {
            Self::Image { input_ids, .. } => {
                inputs.iter().any(|input| input_ids.contains(&input.id))
            }
            Self::Held | Self::Missing => false,
        }
    }
}

fn visible(contract: Contract, baseline: &View<'_>, current: &View<'_>, combined: bool) -> bool {
    let changed = |region| baseline.changed(current, region);
    contract
        .response
        .first()
        .is_some_and(|first| changed(first.region))
        || combined
            && contract
                .response
                .reply()
                .is_some_and(|reply| changed(reply.region))
}

fn stable(current: &View<'_>, settled: &View<'_>, contract: Contract, workload: Workload) -> bool {
    let same = |region: Region| match workload {
        Workload::Idle => !current.changed(settled, region),
        Workload::SustainedOutput | Workload::Replay => current.same_geometry(settled, region),
    };
    contract
        .response
        .first()
        .is_none_or(|first| same(first.region))
        && contract
            .response
            .reply()
            .is_none_or(|reply| same(reply.region))
}

fn check_drag_target(
    case: &Case,
    trace: &Trace,
    baseline: &View<'_>,
    expected: &View<'_>,
    index: usize,
) -> Result<(), Problem> {
    let target = match (case.action, case.route) {
        (Action::Direct(Gesture::SplitDrag | Gesture::SplitPrecise), Route::Drag) => {
            DividerTarget::Pointer
        }
        (Action::Direct(Gesture::SplitSnap), Route::Drag) => DividerTarget::Snap,
        (Action::Direct(Gesture::SplitClamp), Route::Drag) => DividerTarget::Limit,
        (Action::Direct(Gesture::SplitBalance), Route::Pointer) => DividerTarget::Balance,
        _ => return Ok(()),
    };

    let point = trace
        .inputs
        .last()
        .and_then(|input| input.pointer)
        .ok_or_else(|| gap(index, Gap::Input))?;
    if !baseline.moved_divider_to(expected, point, target) {
        return Err(gap(index, Gap::InvalidReference));
    }

    Ok(())
}

fn matches_inputs(trace: &Trace, observed: &[u64], case: &Case) -> bool {
    let ordered = trace.inputs.iter().map(|input| input.id);
    observed.iter().copied().eq(ordered)
        || case.contract.motion == Motion::Drag
            && case.route == Route::Drag
            && observed.len() == 1
            && trace.inputs.iter().all(|input| input.pointer.is_some())
            && trace
                .inputs
                .last()
                .is_some_and(|input| observed[0] == input.id)
}

const fn presentation(
    trace: &Trace,
    frame: &Frame,
    event: Option<Presentation>,
    index: usize,
) -> Result<Option<Presentation>, Problem> {
    match (trace.evidence, frame.sequence, event) {
        (Evidence::Display, Some(sequence), Some(event))
            if event.sequence == sequence
                && event.at == frame.at
                && event.start <= event.at
                && event.refresh > 0 =>
        {
            Ok(Some(event))
        }
        (Evidence::Display, None, None) | (Evidence::Model | Evidence::Headless, _, None) => {
            Ok(None)
        }
        _ => Err(gap(index, Gap::Presentation)),
    }
}

struct Schedule {
    first: usize,
    settled: usize,
}

impl Schedule {
    fn read(trace: &Trace) -> Result<Self, Problem> {
        validate_inputs(trace)?;
        evidence::validate(trace)?;
        let mut first = None;
        let mut settled = None;
        let mut latest = None;
        let mut previous_at = trace.inputs[0].start;
        let mut next = trace.next.sequence;
        for (index, frame) in trace.frames.iter().enumerate() {
            if frame.at < previous_at {
                return Err(gap(index, Gap::Refresh));
            }
            previous_at = frame.at;

            let Some(sequence) = frame.sequence else {
                continue;
            };
            if sequence != next
                || first.is_none() && frame.at != trace.next.at
                || latest.is_some_and(|tick| tick >= frame.at)
            {
                return Err(gap(index, Gap::Refresh));
            }

            next = next
                .checked_add(1)
                .ok_or_else(|| gap(index, Gap::Refresh))?;
            first.get_or_insert(index);
            latest = Some(frame.at);
            if frame.at >= trace.settled_at {
                settled.get_or_insert(index);
            }
        }

        let last = trace.frames.len().saturating_sub(1);
        let first = first.ok_or_else(|| gap(last, Gap::Refresh))?;
        let settled = settled.ok_or_else(|| gap(last, Gap::FinalFrame))?;
        if latest == Some(trace.frames[settled].at) {
            return Err(gap(last, Gap::FinalFrame));
        }

        Ok(Self { first, settled })
    }

    fn result(
        &self,
        contract: Contract,
        trace: &Trace,
        before: &View<'_>,
    ) -> Result<Option<usize>, Problem> {
        let Some(reply) = contract.response.reply() else {
            return Ok(None);
        };
        let Some(at) = trace.reply_at else {
            return Err(gap(self.first, Gap::Reply));
        };

        if trace.inputs.last().is_none_or(|input| at < input.start)
            || at > trace.frames[self.settled].at
        {
            return Err(gap(self.settled, Gap::Reply));
        }

        let settled = reference(&trace.frames[self.settled].expected, self.settled)?;
        let mut pending = None;
        for (index, frame) in trace.frames[..=self.settled].iter().enumerate() {
            if frame.sequence.is_none() {
                continue;
            }

            let expected = reference(&frame.expected, index)?;
            if frame.at < at {
                pending = Some(expected);
                continue;
            }

            let prior = pending.as_ref().unwrap_or(before);
            let changed = expected.content_changed(prior, reply.region);
            if let Capture::Image {
                presented: Some(event),
                ..
            } = &frame.capture
                && event.start < at
            {
                if changed {
                    return Err(gap(index, Gap::Presentation));
                }
                pending = Some(expected);
                continue;
            }

            if !changed
                || matches!(trace.workload, Workload::Idle)
                    && expected.content_changed(&settled, reply.region)
            {
                return Err(gap(index, Gap::InvalidReference));
            }
            return Ok(Some(index));
        }

        Err(gap(self.settled, Gap::Reply))
    }
}

fn validate_inputs(trace: &Trace) -> Result<(), Problem> {
    if trace.revision.trim().is_empty() || trace.inputs.is_empty() {
        return Err(gap(0, Gap::Input));
    }

    let mut ids = HashSet::new();
    let mut previous_end = 0;
    for input in &trace.inputs {
        if input.start < previous_end
            || input.end < input.start
            || input.start >= trace.next.at
            || !ids.insert(input.id)
        {
            return Err(gap(0, Gap::Input));
        }

        previous_end = input.end;
    }

    Ok(())
}

fn reference(scene: &Scene, index: usize) -> Result<View<'_>, Problem> {
    View::try_new(scene).map_err(|_| gap(index, Gap::InvalidReference))
}

const fn gap(frame: usize, reason: Gap) -> Problem {
    Problem {
        frame,
        issue: Issue::Unverified(reason),
    }
}

const fn failed(frame: usize, reason: Defect) -> Problem {
    Problem {
        frame,
        issue: Issue::Failed(reason),
    }
}
