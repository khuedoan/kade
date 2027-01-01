//! Check the supplied timeline before matching images. Replaying a capture
//! can reject inconsistent evidence. It cannot certify the producer's clock.

use super::super::{Capture, Direction, Evidence, Frame, Gap, Link, Problem, Trace};

pub(super) fn validate(trace: &Trace) -> Result<(), Problem> {
    check_link(trace)?;

    if trace.evidence == Evidence::Display {
        check_display(trace)?;
    }
    Ok(())
}

fn check_link(trace: &Trace) -> Result<(), Problem> {
    let Link::Remote {
        direction,
        added_ms,
        measured_round_trip_ns,
    } = trace.link
    else {
        return Ok(());
    };

    let legs = match direction {
        Direction::ToHost | Direction::ToClient => 1,
        Direction::Both => 2,
    };
    let minimum = u64::from(added_ms) * legs * 1_000_000;
    match measured_round_trip_ns {
        Some(ns) if ns == 0 || ns < minimum => return Err(super::gap(0, Gap::RoundTrip)),
        None if trace.evidence == Evidence::Display => return Err(super::gap(0, Gap::RoundTrip)),
        _ => {}
    }

    if let (Some(reply), Some(last)) = (trace.reply_at, trace.inputs.last())
        && reply.saturating_sub(last.start) < minimum
    {
        return Err(super::gap(0, Gap::Reply));
    }

    Ok(())
}

fn period(frame: &Frame) -> Option<u64> {
    match frame.capture {
        Capture::Image {
            presented: Some(event),
            ..
        } => Some(u64::from(event.refresh)),
        _ => None,
    }
}

fn check_display(trace: &Trace) -> Result<(), Problem> {
    let ticks = trace
        .frames
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame.sequence.is_some());
    let mut interval = ticks
        .clone()
        .find_map(|(_, frame)| period(frame))
        .ok_or_else(|| super::gap(0, Gap::Presentation))?;
    let mut previous = trace.inputs[0].start;

    for (index, frame) in ticks {
        let next = period(frame).unwrap_or(interval);
        if next == 0 {
            return Err(super::gap(index, Gap::Presentation));
        }
        if frame.at.saturating_sub(previous) > next.max(interval) + 1 {
            return Err(super::gap(index, Gap::Refresh));
        }

        previous = frame.at;
        interval = next;
    }
    Ok(())
}
