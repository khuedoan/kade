//! An observation can agree with a mistaken reference or an impossible clock.

use super::{
    Action, Builtin, Capture, Direction, Evidence, Gap, Issue, Link, Presentation, Route, TICK,
    Trace, Workload,
};
use crate::trace;

fn unverified(trace: &Trace, expected: Gap) {
    let problem = trace::inspect(&super::split(), trace).expect_err("bad evidence");
    assert_eq!(problem.issue, Issue::Unverified(expected));
}

fn display(mut trace: Trace) -> Trace {
    trace.evidence = Evidence::Display;
    for frame in &mut trace.frames {
        let Capture::Image { presented, .. } = &mut frame.capture else {
            continue;
        };
        *presented = Some(Presentation {
            start: frame.at - 1,
            at: frame.at,
            refresh: u32::try_from(TICK).expect("tick period fits"),
            sequence: frame.sequence.expect("display tick"),
            flags: 0,
        });
    }
    trace
}

#[test]
fn the_target_must_follow_the_last_pointer_even_when_ids_match() {
    let mut trace = super::drag();
    trace.inputs[0].pointer = Some([895, 12]);
    unverified(&trace, Gap::InvalidReference);

    trace.inputs[0].pointer = None;
    unverified(&trace, Gap::Input);
}

#[test]
fn a_stale_reply_in_the_reference_cannot_pass_as_idle() {
    let mut trace = super::drag();
    trace.frames[3] = super::frame(4, super::editor(250, 10));
    unverified(&trace, Gap::InvalidReference);

    trace.workload = Workload::SustainedOutput;
    trace.frames[3] = super::frame(4, super::editor(250, 12));
    trace::inspect(&super::split(), &trace).expect("ongoing output can update the same terminal");
}

#[test]
fn a_reply_must_appear_on_the_first_eligible_refresh() {
    let mut trace = super::drag();
    trace.frames[2] = super::frame(3, super::editor(250, 10));
    trace.settled_at = 4 * TICK;
    unverified(&trace, Gap::InvalidReference);

    let mut submitted = display(trace);
    let Capture::Image {
        presented: Some(event),
        ..
    } = &mut submitted.frames[2].capture
    else {
        panic!("expected a display event");
    };
    event.start = submitted.reply_at.expect("editor reply") - 1;
    let valid =
        trace::inspect(&super::split(), &submitted).expect("already submitted before the reply");
    assert_eq!(valid.result_at, Some(4 * TICK));
}

#[test]
fn the_first_display_refresh_cannot_be_selected_half_a_second_late() {
    let mut trace = super::drag();
    let delay = 500_000_000;
    trace.next.at += delay;
    trace.settled_at += delay;
    trace.reply_at = trace.reply_at.map(|at| at + delay);
    for frame in &mut trace.frames {
        frame.at += delay;
    }
    unverified(&display(trace), Gap::Refresh);
}

#[test]
fn contiguous_sequence_numbers_cannot_hide_a_gap_in_timestamps() {
    let mut trace = super::drag();
    trace.frames[3].at += TICK / 2;
    unverified(&display(trace), Gap::Refresh);
}

#[test]
fn both_directions_contribute_to_the_measured_round_trip() {
    for (direction, minimum) in [
        (Direction::ToHost, 5_000_000),
        (Direction::ToClient, 5_000_000),
        (Direction::Both, 10_000_000),
    ] {
        let mut trace = display(super::drag());
        let link = |ns| Link::Remote {
            direction,
            added_ms: 5,
            measured_round_trip_ns: Some(ns),
        };
        trace.reply_at = Some(10_000_020);
        trace.link = link(minimum - 1);
        unverified(&trace, Gap::RoundTrip);

        trace.link = link(minimum);
        trace::inspect(&super::split(), &trace).expect("the declared delay fits");
    }
}

#[test]
fn a_quiet_action_requires_a_display_observation() {
    let copy = super::case(Action::Command(Builtin::CopyBlockId), Route::Binding);
    let mut trace = display(super::model(vec![
        super::frame(1, super::editor(200, 10)),
        super::frame(2, super::editor(200, 10)),
    ]));
    trace::inspect(&copy, &trace).expect("same image observed twice");
    for frame in &mut trace.frames {
        frame.capture = Capture::Held;
    }
    let problem = trace::inspect(&copy, &trace).expect_err("no display event");
    assert_eq!(problem.issue, Issue::Unverified(Gap::Presentation));
}
