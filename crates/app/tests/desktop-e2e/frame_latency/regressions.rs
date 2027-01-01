//! Synthetic event records exercise the real trace parser and delivery logic.
//! Times are monotonic nanoseconds. The presenter can update before dispatch,
//! submit without a redraw and reply well after the recorder's first flush.

use super::input::Trigger;
use super::presentation::{Budget, Delivery};
use super::probe::{Captured, Sample};
use super::ui_trace::Event;
use super::{BUDGET_NS, trace};
use nix::time::ClockId;

const SENT: u64 = 10_000_000;
const FIRST: u64 = SENT + 2_000_000;
const FINISHED: u64 = SENT + 3 * BUDGET_NS;

struct Recording {
    events: Vec<Event>,
    captures: Vec<Captured>,
}

fn input(id: u64, kind: &str, at: u64) -> Event {
    Event::Input {
        id,
        start: at,
        end: at + 1,
        kind: kind.to_owned(),
        invalidated: true,
    }
}

fn presented(start: u64, at: u64, sequence: u64) -> Event {
    Event::Presented {
        start,
        at,
        refresh: u32::try_from(BUDGET_NS).expect("one interval"),
        sequence,
        flags: 1,
    }
}

fn encoded(events: &[Event]) -> String {
    events
        .iter()
        .map(|e| serde_json::to_string(e).expect("serializable trace"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl Recording {
    fn new() -> Self {
        let mut recording = Self {
            events: vec![Event::Clock {
                id: u32::from_ne_bytes(ClockId::CLOCK_MONOTONIC.as_raw().to_ne_bytes()),
            }],
            captures: Vec::new(),
        };
        recording.commit(1, SENT - 3_000_000, FIRST - BUDGET_NS, 7);
        recording
    }

    fn key() -> Self {
        let mut recording = Self::new();
        recording.events.push(input(1, "key_down", SENT + 100));
        recording
    }

    fn draw(&mut self, id: u32, start: u64) {
        self.events.extend([
            Event::Draw {
                start,
                end: start + 2,
            },
            Event::Scene { id, at: start + 1 },
            Event::Frame {
                dirty: Some(start),
                draw_start: start,
                draw_end: start + 2,
                submit_start: start + 3,
                submit_end: start + 6,
            },
        ]);
    }

    fn commit(&mut self, id: u32, start: u64, at: u64, sequence: u64) {
        self.draw(id, start);
        self.events.extend([
            Event::Submitted {
                start: start + 4,
                end: start + 5,
            },
            presented(start + 4, at, sequence),
        ]);
    }

    fn capture(&mut self, id: u32, at: u64) {
        self.captures.push(Captured {
            at,
            scene: Some(id),
            expected: false,
        });
    }

    fn analyze(mut self, trigger: Trigger) -> Delivery {
        self.events.push(Event::Flushed { through: FINISHED });
        let trace = trace::parse(&encoded(&self.events), FINISHED)
            .expect("valid trace")
            .expect("flushed");
        let sample = Sample {
            sent: SENT,
            finished: FINISHED,
            captures: self.captures,
        };
        let dispatch = trigger.dispatch(SENT, &trace.inputs, &trace.draws);
        trace.frames.analyze(&sample, dispatch)
    }

    fn response(mut self, id: u32, trigger: Trigger) -> Delivery {
        self.captures.push(Captured {
            at: FINISHED - 1,
            scene: Some(id),
            expected: true,
        });
        self.analyze(trigger)
    }
}

#[test]
fn the_first_terminal_commit_can_be_unrelated_to_the_requested_change() {
    let mut r = Recording::key();
    r.commit(2, SENT + 200, FIRST, 8);
    r.capture(2, FIRST + 1);
    r.commit(3, FIRST + 500, FIRST + BUDGET_NS, 9);
    let delivery = r.response(3, Trigger::Key);

    assert_eq!(
        delivery.response.expect("matching submission").submitted,
        FIRST + 504
    );
    assert_eq!(delivery.missed_refreshes, Ok(1));
    assert_eq!(delivery.budget, Budget::Late);
}

#[test]
fn a_delayed_capture_does_not_add_latency_to_the_matching_presentation() {
    let mut r = Recording::key();
    r.commit(2, SENT + 200, FIRST, 8);
    r.events
        .insert(r.events.len() - 1, Event::Flushed { through: FINISHED });
    let delivery = r.response(2, Trigger::Key);

    assert_eq!(
        delivery.response.expect("late feedback").presentation.at,
        FIRST
    );
    assert_eq!(delivery.missed_refreshes, Ok(0));
    assert_eq!(delivery.budget, Budget::Within);
}

#[test]
fn a_capture_can_precede_feedback_but_not_its_renderer_submission() {
    for (at, matched) in [(SENT + 150, false), (FIRST - 1, true)] {
        let mut r = Recording::key();
        r.commit(2, SENT + 200, FIRST, 8);
        r.captures.push(Captured {
            at,
            scene: Some(2),
            expected: true,
        });

        let delivery = r.analyze(Trigger::Key);
        assert_eq!(delivery.response.is_ok(), matched);
        assert_eq!(delivery.missed_refreshes.is_ok(), matched);
    }
}

#[test]
fn a_counter_alone_cannot_prove_synchronized_refresh() {
    for unsynchronized in [7, 8] {
        let mut r = Recording::key();
        r.commit(2, SENT + 200, FIRST, 8);
        for event in &mut r.events {
            if let Event::Presented {
                sequence, flags, ..
            } = event
                && *sequence == unsynchronized
            {
                *flags = 0;
            }
        }

        let delivery = r.response(2, Trigger::Key);
        assert!(delivery.response.is_ok(), "the scene and timestamp match");
        assert!(
            delivery.missed_refreshes.is_err(),
            "sequence {unsynchronized}"
        );
    }
}

#[test]
fn an_idle_represent_can_recover_a_discarded_scene_without_a_second_draw() {
    let mut r = Recording::key();
    r.draw(2, SENT + 200);
    r.events.extend([
        Event::Submitted {
            start: SENT + 204,
            end: SENT + 205,
        },
        Event::Discarded { start: SENT + 204 },
        Event::Submitted {
            start: SENT + 400,
            end: SENT + 401,
        },
        presented(SENT + 400, FIRST, 8),
    ]);

    let delivery = r.response(2, Trigger::Key);
    assert_eq!(
        delivery.response.expect("re-presented scene").submitted,
        SENT + 400
    );
    assert_eq!(delivery.discarded, 1);
    assert_eq!(delivery.missed_refreshes, Ok(0));
}

#[test]
fn a_late_or_missing_submission_misses_the_budget_without_a_refresh_guess() {
    let mut r = Recording::key();
    r.draw(2, SENT + 200);
    let delivery = r.analyze(Trigger::Key);
    assert_eq!(delivery.deferred, 1);
    assert_eq!(delivery.budget, Budget::NoSubmission);
    assert!(delivery.missed_refreshes.is_err(), "no counter evidence");

    let mut r = Recording::key();
    r.commit(2, SENT + BUDGET_NS + 1, FIRST + BUDGET_NS, 9);
    let delivery = r.response(2, Trigger::Key);
    assert_eq!(delivery.budget, Budget::NoSubmission);
    assert!(
        delivery.missed_refreshes.is_err(),
        "gap before the first commit"
    );
}

#[test]
fn a_capture_gap_timer_or_zero_counter_never_proves_next_refresh() {
    for sequence in [0, 9] {
        let mut r = Recording::key();
        r.commit(2, SENT + 200, FIRST, sequence);
        let delivery = r.response(2, Trigger::Key);
        assert!(delivery.response.is_ok(), "the timestamp is available");
        assert!(
            delivery.missed_refreshes.is_err(),
            "missing counter must stay unknown"
        );
    }

    let mut r = Recording::key();
    r.commit(2, SENT + 200, FIRST, 8);
    r.commit(3, FIRST + 200, FIRST + BUDGET_NS, 9);
    let delivery = r.response(3, Trigger::Key);
    assert!(
        delivery.missed_refreshes.is_err(),
        "did not see the intermediate scene"
    );
}

#[test]
fn missing_mismatched_and_stale_evidence_cannot_claim_a_response() {
    for problem in [
        "pending",
        "wrong scene",
        "old scene",
        "no clock",
        "wrong clock",
        "wrong draw",
        "occluded",
    ] {
        let mut r = Recording::key();
        r.commit(2, SENT + 200, FIRST, 8);
        let mut id = 2;
        match problem {
            "pending" => {
                r.events.pop();
            }
            "wrong scene" => id = 3,
            "old scene" => id = 1,
            "no clock" => {
                r.events.remove(0);
            }
            "wrong clock" => r.events[0] = Event::Clock { id: u32::MAX },
            "wrong draw" => r.events.push(Event::Scene {
                id: 3,
                at: SENT + 202,
            }),
            "occluded" => r.capture(2, FIRST + 1),
            _ => unreachable!(),
        }
        let delivery = r.response(id, Trigger::Key);
        assert!(delivery.response.is_err(), "{problem}");
        assert!(delivery.missed_refreshes.is_err(), "{problem}");
        assert_eq!(delivery.budget, Budget::Unverified, "{problem}");
    }
}

#[test]
fn the_response_must_follow_the_latest_dispatched_motion() {
    let motion = Trigger::Motion { sent: 3 };
    let mut r = Recording::new();
    r.events.push(input(1, "mouse_move", SENT + 100));
    r.commit(2, SENT + 200, FIRST, 8);
    r.events.push(input(2, "mouse_move", SENT + 400));
    assert!(r.response(2, motion).response.is_err(), "stale position");

    let mut r = Recording::new();
    r.events.push(input(1, "mouse_move", SENT + 400));
    r.commit(2, SENT + 600, FIRST, 8);
    assert_eq!(r.response(2, motion).missed_refreshes, Ok(0));
}

#[test]
fn discrete_actions_must_reach_the_app_in_order() {
    for (trigger, kinds) in [
        (Trigger::KeyThenText, ["key_down", "key_up", "key_down"]),
        (
            Trigger::DragAndRelease,
            ["mouse_down", "mouse_move", "mouse_up"],
        ),
    ] {
        for order in [&[0, 1, 2][..], &[0, 2, 1], &[0, 2], &[0, 1, 2, 2]] {
            let mut r = Recording::new();
            for (time, &index) in (SENT + 100..).zip(order) {
                r.events.push(input(time - SENT - 99, kinds[index], time));
            }
            r.commit(2, SENT + 200, FIRST, 8);
            let delivery = r.response(2, trigger);
            assert_eq!(
                delivery.response.is_ok(),
                order == [0, 1, 2],
                "{trigger:?} {order:?}"
            );
        }
    }
}

#[test]
fn traces_with_ambiguous_or_lost_events_are_rejected() {
    let mut r = Recording::key();
    r.commit(2, SENT + 200, FIRST, 8);
    let text = encoded(&r.events);
    assert!(
        trace::parse(&text, FINISHED)
            .expect("complete lines")
            .is_none(),
        "still exporting"
    );
    for extra in [
        Event::Lost { count: 1 },
        input(1, "key_up", SENT + 299),
        input(3, "key_up", SENT + 299),
        input(2, "key_up", SENT + 99),
        Event::Discarded { start: SENT + 204 },
        Event::Submitted {
            start: SENT + 204,
            end: SENT + 205,
        },
        Event::Scene {
            id: 2,
            at: SENT + 201,
        },
        Event::Draw { start: 9, end: 8 },
    ] {
        let trailer = encoded(&[extra, Event::Flushed { through: FINISHED }]);
        assert!(
            trace::parse(&format!("{text}\n{trailer}"), FINISHED).is_err(),
            "{trailer}"
        );
    }
}

#[test]
fn merged_positions_are_counted_at_dispatch_and_at_draw() {
    let mut r = Recording::new();
    r.events.extend([
        input(1, "mouse_move", SENT + 100),
        input(2, "mouse_move", SENT + 110),
        input(3, "mouse_move", SENT + 300),
        Event::Draw {
            start: SENT + 200,
            end: SENT + 210,
        },
        Event::Flushed { through: FINISHED },
    ]);
    let trace = trace::parse(&encoded(&r.events), FINISHED)
        .expect("valid trace")
        .expect("flushed");

    let motion = Trigger::Motion { sent: 4 };
    let dispatch = motion
        .dispatch(SENT, &trace.inputs, &trace.draws)
        .expect("motion");
    assert_eq!(dispatch.id, Some(3));
    assert_eq!(dispatch.cause, SENT + 300);
    assert_eq!(dispatch.combined_motion, 2);
}

#[test]
fn a_missing_capture_or_a_missing_presentation_cannot_prove_a_miss() {
    for pending in [true, false] {
        let mut r = Recording::key();
        r.commit(2, SENT + 1000, FIRST, 8);
        if pending {
            r.events.pop();
        }
        r.commit(3, FIRST + 500, FIRST + BUDGET_NS, 9);
        let delivery = r.response(3, Trigger::Key);
        assert_eq!(delivery.pending, usize::from(pending));
        assert_eq!(delivery.budget, Budget::Unverified);
        assert!(delivery.missed_refreshes.is_err(), "no earlier proof");
    }
}
