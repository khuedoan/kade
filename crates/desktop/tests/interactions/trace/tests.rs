//! Small, synthetic traces exercise the verifier. They never count as display results.

mod gestures;
mod validity;

use super::super::catalog::{self, Action, Case, Gesture, Region, Route};
use super::super::report;
use super::{
    Bounds, Capture, Defect, Direction, Evidence, Frame, Gap, Input, Issue, Link, Marker,
    Presentation, Problem, Refresh, Scene, Trace, Workload,
};
use kade_config::commands::Builtin;

const TICK: u64 = 4_166_667;
const FIRST: u64 = 7;

fn case(action: Action, route: Route) -> Case {
    catalog::cases()
        .into_iter()
        .find(|case| case.action == action && case.route == route)
        .expect("the fixture must name a registered action and path")
}

fn split() -> Case {
    case(Action::Direct(Gesture::SplitDrag), Route::Drag)
}

fn marker(selector: &str, region: Region, x: i32, fingerprint: u64) -> Marker {
    Marker {
        selector: selector.into(),
        region,
        bounds: Bounds {
            x,
            y: 8,
            width: 24,
            height: 24,
        },
        fingerprint,
    }
}

fn editor(x: i32, content: u64) -> Scene {
    vec![
        marker("window", Region::Window, 0, 1),
        marker("tools", Region::SidebarTools, 12, 1),
        marker("divider", Region::Divider, x, 1),
        marker("editor", Region::Terminal, 80, content),
        marker("cursor", Region::Cursor, 92, 1),
    ]
}

fn frame(number: u64, expected: Scene) -> Frame {
    Frame {
        at: TICK * number,
        sequence: Some(FIRST + number - 1),
        capture: Capture::Image {
            input_ids: vec![1],
            observed: expected.clone(),
            presented: None,
        },
        expected,
    }
}

fn model(frames: Vec<Frame>) -> Trace {
    Trace {
        revision: "synthetic".into(),
        seed: 17,
        evidence: Evidence::Model,
        workload: Workload::Idle,
        link: Link::Local,
        inputs: vec![Input {
            id: 1,
            start: 10,
            end: 20,
            pointer: None,
        }],
        next: Refresh {
            sequence: FIRST,
            at: TICK,
        },
        reply_at: None,
        settled_at: TICK,
        before: editor(200, 10),
        frames,
    }
}

fn drag() -> Trace {
    let mut trace = model(vec![
        frame(1, editor(250, 10)),
        frame(2, editor(250, 10)),
        frame(3, editor(250, 11)),
        frame(4, editor(250, 11)),
        frame(5, editor(250, 11)),
    ]);
    trace.inputs[0].pointer = Some([250, 12]);
    trace.reply_at = Some(2 * TICK + 12);
    trace.settled_at = 3 * TICK;
    trace
}

fn image(frame: &mut Frame) -> &mut Scene {
    let Capture::Image { observed, .. } = &mut frame.capture else {
        panic!("fault injection needs a captured image");
    };
    observed
}

fn fault(index: usize, defect: Defect, inject: impl FnOnce(&mut Frame)) {
    let mut trace = drag();
    inject(&mut trace.frames[index]);

    let problem = super::inspect(&split(), &trace).expect_err("one bad frame must fail");
    assert_eq!(
        problem,
        Problem {
            frame: index,
            issue: Issue::Failed(defect)
        }
    );
}

#[test]
fn a_correct_final_image_does_not_hide_a_single_bad_frame() {
    fault(1, Defect::Blank, |frame| image(frame).clear());
    fault(1, Defect::Shifted("tools".into()), |frame| {
        image(frame)[1].bounds.x += 1;
    });
    fault(1, Defect::Missing("tools".into()), |frame| {
        image(frame).remove(1);
    });
    fault(1, Defect::Duplicate("tools".into()), |frame| {
        let duplicate = image(frame)[1].clone();
        image(frame).push(duplicate);
    });
    fault(1, Defect::Unexpected("placeholder".into()), |frame| {
        image(frame).push(marker("placeholder", Region::Notice, 0, 1));
    });
    fault(1, Defect::Stale("cursor".into()), |frame| {
        image(frame)[4].fingerprint = 42;
    });
    fault(3, Defect::Stale("editor".into()), |frame| {
        image(frame)[3].fingerprint = 10;
    });
    fault(3, Defect::Shifted("divider".into()), |frame| {
        image(frame)[2].bounds.x -= 1;
    });
}

#[test]
fn a_late_response_fails_even_if_the_next_image_is_correct() {
    fault(0, Defect::Late, |frame| frame.capture = Capture::Held);
    fault(0, Defect::Late, |frame| *image(frame) = editor(200, 10));

    fault(0, Defect::Late, |frame| *image(frame) = editor(200, 99));
}

#[test]
fn intermediate_draws_cannot_hide_a_flash_or_replace_a_presentation() {
    let mut trace = drag();
    let mut redraw = trace.frames[0].clone();
    redraw.at = TICK / 2;
    redraw.sequence = None;
    trace.frames.insert(0, redraw);
    trace.frames[1].capture = Capture::Held;

    let error = super::inspect(&split(), &trace).expect_err("drawn but missed the refresh");
    assert_eq!(error.issue, Issue::Failed(Defect::Late));

    image(&mut trace.frames[0]).clear();
    let error = super::inspect(&split(), &trace).expect_err("flash before the first refresh");
    assert_eq!(error.issue, Issue::Failed(Defect::Blank));
}

#[test]
fn the_reference_cannot_move_fixed_controls_or_jump_on_release() {
    for (frame, marker) in [(1, 1), (3, 2)] {
        let mut trace = drag();
        let target = &mut trace.frames[frame];
        image(target)[marker].bounds.y += 1;
        target.expected[marker].bounds.y += 1;

        let error = super::inspect(&split(), &trace).expect_err("invalid reference");
        assert_eq!(error.issue, Issue::Unverified(Gap::InvalidReference));
    }
}

#[test]
fn deliberate_motion_and_a_late_host_result_are_independent() {
    for workload in [Workload::Idle, Workload::SustainedOutput, Workload::Replay] {
        for added_ms in [50_u16, 100, 200, 300] {
            let delay = u64::from(added_ms) * 1_000_000;
            let reply = 20 + delay;
            let ready = reply.div_ceil(TICK);
            let frames = (1..=ready + 1)
                .map(|tick| {
                    let content = if tick < ready { 10 } else { 11 };
                    let mut sample = frame(tick, editor(250, content));
                    if tick != 1 && tick != ready {
                        sample.capture = Capture::Held;
                    }
                    sample
                })
                .collect();
            let mut trace = model(frames);
            trace.inputs[0].pointer = Some([250, 12]);
            trace.workload = workload;
            trace.link = Link::Remote {
                direction: Direction::ToHost,
                added_ms,
                measured_round_trip_ns: None,
            };
            trace.reply_at = Some(reply);
            trace.settled_at = reply;

            let measurements =
                super::inspect(&split(), &trace).expect("prompt feedback and a later valid reply");
            assert_eq!(measurements.evidence, Evidence::Model);
            assert_eq!(measurements.first_local_at, Some(TICK));
            assert_eq!(measurements.result_at, Some(ready * TICK));
            assert_eq!(measurements.first_presented, None);
        }
    }
}

#[test]
fn only_pointer_motion_may_combine_and_the_latest_position_must_win() {
    let mut trace = drag();
    trace.inputs.insert(
        0,
        Input {
            id: 2,
            start: 1,
            end: 5,
            pointer: Some([235, 12]),
        },
    );
    super::inspect(&split(), &trace).expect("the last pointer won");

    let Capture::Image { input_ids, .. } = &mut trace.frames[0].capture else {
        panic!("expected captured drag");
    };
    *input_ids = vec![2];
    let error = super::inspect(&split(), &trace).expect_err("an old pointer won");
    assert_eq!(error.issue, Issue::Failed(Defect::WrongInput));

    let mut trace = drag();
    image(&mut trace.frames[0])[2].bounds.x = 235;
    let error =
        super::inspect(&split(), &trace).expect_err("the marker disagrees with the input id");
    assert_eq!(
        error.issue,
        Issue::Failed(Defect::Shifted("divider".into()))
    );
}

#[test]
fn repeated_keys_need_ordered_evidence_even_when_the_program_owns_echo() {
    let key = case(Action::Direct(Gesture::Repeat), Route::Keyboard);
    let mut trace = model(vec![
        frame(1, editor(200, 10)),
        frame(2, editor(200, 11)),
        frame(3, editor(200, 11)),
    ]);
    trace.inputs.push(Input {
        id: 2,
        start: 21,
        end: 30,
        pointer: None,
    });
    trace.reply_at = Some(TICK + 10);
    trace.settled_at = 2 * TICK;
    let update = |trace: &mut Trace, ids| {
        let Capture::Image { input_ids, .. } = &mut trace.frames[1].capture else {
            panic!("expected program echo");
        };
        *input_ids = ids;
    };

    update(&mut trace, vec![1, 2]);
    let measurements = super::inspect(&key, &trace).expect("in-order echo");
    assert_eq!(measurements.first_local_at, None);
    assert_eq!(measurements.result_at, Some(2 * TICK));

    let mut overlap = trace.clone();
    overlap.inputs[0].end = 3 * TICK;
    let error = super::inspect(&key, &overlap).expect_err("first key still dispatching");
    assert_eq!(error.issue, Issue::Unverified(Gap::Input));

    let mut early = trace.clone();
    early.reply_at = Some(early.inputs[1].start - 1);
    let error = super::inspect(&key, &early).expect_err("echo before the last key");
    assert_eq!(error.issue, Issue::Unverified(Gap::Reply));

    update(&mut trace, vec![2, 1]);
    let error = super::inspect(&key, &trace).expect_err("out-of-order keys");
    assert_eq!(error.issue, Issue::Failed(Defect::WrongInput));
}

#[test]
fn a_quiet_action_cannot_claim_an_unexpected_repaint() {
    let copy = case(Action::Command(Builtin::CopyBlockId), Route::Binding);
    let mut trace = model(vec![frame(1, editor(200, 10)), frame(2, editor(200, 10))]);
    super::inspect(&copy, &trace).expect("copying an ID preserves the image");

    trace.frames[0] = frame(1, editor(200, 12));
    let error = super::inspect(&copy, &trace).expect_err("obsolete paint exception");
    assert_eq!(error.issue, Issue::Failed(Defect::UnexpectedPaint));
}

#[test]
fn incomplete_capture_stays_unverified() {
    let check = |trace: &Trace, expected| {
        let error = super::inspect(&split(), trace).expect_err("unverified capture");
        assert_eq!(error.issue, Issue::Unverified(expected));
    };
    let mut missing = drag();
    missing.frames[1].capture = Capture::Missing;
    check(&missing, Gap::Capture);

    let mut skipped = drag();
    skipped.frames.remove(1);
    check(&skipped, Gap::Refresh);

    let mut early = drag();
    early.frames.truncate(3);
    check(&early, Gap::FinalFrame);

    let mut reply = drag();
    reply.reply_at = None;
    check(&reply, Gap::Reply);

    let mut display = drag();
    display.evidence = Evidence::Display;
    check(&display, Gap::Presentation);
    display.link = Link::Remote {
        direction: Direction::Both,
        added_ms: 50,
        measured_round_trip_ns: None,
    };
    check(&display, Gap::RoundTrip);
}

#[test]
fn display_events_must_match_the_refresh_and_cannot_upgrade_a_model() {
    let mut trace = drag();
    for frame in &mut trace.frames {
        let Capture::Image { presented, .. } = &mut frame.capture else {
            panic!("expected captured frame");
        };
        *presented = Some(Presentation {
            start: frame.at - 3,
            at: frame.at,
            refresh: u32::try_from(TICK).expect("frame period"),
            sequence: frame.sequence.expect("clock tick"),
            flags: 0,
        });
    }

    let error = super::inspect(&split(), &trace).expect_err("model with display events");
    assert_eq!(error.issue, Issue::Unverified(Gap::Presentation));

    trace.evidence = Evidence::Display;
    let measurements = super::inspect(&split(), &trace).expect("matching presentation fields");
    let first = measurements.first_presented.expect("matched event");
    assert_eq!(first.sequence, FIRST);
    assert_eq!(first.at, TICK);

    let mut early = trace.clone();
    let Capture::Image {
        presented: Some(event),
        ..
    } = &mut early.frames[2].capture
    else {
        panic!("expected the host result");
    };
    event.start = early.reply_at.unwrap() - 1;
    let error = super::inspect(&split(), &early).expect_err("submitted before the host replied");
    assert_eq!(error.issue, Issue::Unverified(Gap::Presentation));

    if let Capture::Image {
        presented: Some(event),
        ..
    } = &mut trace.frames[0].capture
    {
        event.sequence += 1;
    }
    let error = super::inspect(&split(), &trace).expect_err("unrelated presentation");
    assert_eq!(error.issue, Issue::Unverified(Gap::Presentation));
}

#[test]
fn replay_rechecks_the_frames_and_keeps_evidence_for_each_failure() {
    let case = split();
    let mut trace = drag();
    let mut captures = Vec::new();
    report::check(&mut captures, &case, &trace).expect("good fixture");

    image(&mut trace.frames[1]).clear();
    report::check(&mut captures, &case, &trace).expect_err("blank image");
    trace.frames[1].capture = Capture::Missing;
    report::check(&mut captures, &case, &trace).expect_err("missing image");

    let mut replayed = Vec::new();
    let error = report::replay(&captures[..], &mut replayed).expect_err("both bad rows reported");
    assert_eq!(replayed, captures);
    assert!(error.to_string().contains("Blank"));
    assert!(error.to_string().contains("Capture"));
}

#[test]
fn a_report_cannot_redirect_a_trace_to_an_unregistered_path() {
    let mut capture = Vec::new();
    report::check(&mut capture, &split(), &drag()).expect("good fixture");
    let mut row: serde_json::Value = serde_json::from_slice(&capture).expect("JSON record");
    assert_eq!(row["status"], "model");
    assert!(row["measurements"]["first_presented"].is_null());
    row["route"] = "keyboard".into();

    let payload = serde_json::to_vec(&row).expect("edited fixture");
    let error = report::replay(&payload[..], &mut Vec::new()).expect_err("invalid path");
    assert!(error.to_string().contains("Unknown action or path"));
}
