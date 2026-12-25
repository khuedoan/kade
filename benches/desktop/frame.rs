//! Reversible warm updates. Every iteration must prepare a fresh terminal frame.

use super::fixture::{self, Fixture, History};
use gpui::{
    App, BenchAppContext, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Window, point,
};
use kade_client::PaneId;
use kade_desktop::scene::{Builtin, Driver, Workspace};
use std::fmt;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(super) enum Case {
    Typing,
    TypingGrid,
    OutputGrid,
    Output(usize),
    Scroll,
    Overview(History),
}

pub(super) const CASES: [Case; 9] = [
    Case::Typing,
    Case::TypingGrid,
    Case::OutputGrid,
    Case::Output(1),
    Case::Output(64),
    Case::Output(256),
    Case::Scroll,
    Case::Overview(History::Logs),
    Case::Overview(History::Mixed),
];

impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Output(rows) => write!(f, "Output-{rows}-rows"),
            Self::Overview(History::Logs) => f.write_str("Overview16"),
            Self::Overview(History::Mixed) => f.write_str("Overview16Mixed"),
            Self::Typing | Self::TypingGrid | Self::OutputGrid | Self::Scroll => {
                write!(f, "{self:?}")
            }
        }
    }
}

fn logs(rows: usize, batch: char) -> Vec<u8> {
    use std::fmt::Write as _;

    let mut text = String::new();
    for row in 1..=rows {
        write!(
            text,
            "\r\n\x1b[36mworker-{batch}\x1b[0m \x1b[32mok\x1b[0m src/terminal.rs commit {row:04}"
        )
        .expect("format terminal output");
    }

    text.into_bytes()
}

fn echo(driver: &Driver, pane: PaneId, insert: bool, window: &mut Window, cx: &mut App) {
    use kade_protocol::terminal::{Input, KeyAction};

    let key = if insert { "x" } else { "backspace" };
    fixture::press(key, window, cx);
    let inputs = driver.drain(pane, cx).expect("read typed key");
    let [prefix @ .., down, up] = inputs.as_slice() else {
        panic!("expected a press and a release for {key}");
    };
    match (prefix, down) {
        ([], _) => {}
        ([Input::Progress(count)], Input::Intent(view)) => {
            assert_eq!(*count, view.applied, "stale screen for {key}");
        }
        _ => panic!("unexpected input before {key}"),
    }
    for (input, action) in [(down, KeyAction::Press), (up, KeyAction::Release)] {
        let event = input.key_event().expect("terminal key");
        assert_eq!(event.key, key, "wrong terminal key");
        assert_eq!(event.action, action, "wrong key action");
    }
    let echo = if insert {
        assert_eq!(
            down.key_event().expect("key press").text.as_deref(),
            Some("x"),
            "typed text must match the echo"
        );
        b"x".to_vec()
    } else {
        b"\x08 \x08".to_vec()
    };
    fixture::output(driver, pane, echo, cx);
}

fn verify_rows(text: &str, rows: usize, steps: usize, height: u16) {
    let visible = usize::from(height);
    assert_eq!(
        text.lines().count(),
        visible,
        "unexpected blank output rows"
    );

    for (i, line) in text.lines().rev().take(rows * steps).enumerate() {
        let row = rows - i % rows;
        let batch = if (steps - i / rows) % 2 == 1 {
            'A'
        } else {
            'B'
        };
        let expected = format!("worker-{batch} ok src/terminal.rs commit {row:04}");
        assert_eq!(line, expected, "missing, stale or reordered output");
    }
}

struct Update {
    case: Case,
    position: Point<Pixels>,
    batches: [Vec<u8>; 2],
}

impl Update {
    fn step(&self, driver: &Driver, pane: PaneId, steps: usize, window: &mut Window, cx: &mut App) {
        let forward = steps.is_multiple_of(2);
        match self.case {
            Case::Typing | Case::TypingGrid => {
                // Key dispatch may redraw a dirty tree. Let GPUI finish borrowing the root
                // before dispatching, in the same synchronous effect cycle.
                let driver = driver.clone();
                window.defer(cx, move |window, cx| {
                    echo(&driver, pane, forward, window, cx);
                });
            }
            Case::Output(_) | Case::OutputGrid | Case::Overview(_) => {
                fixture::output(driver, pane, self.batches[steps % 2].clone(), cx);
            }
            Case::Scroll => {
                let delta = ScrollDelta::Lines(point(0., if forward { 3. } else { -3. }));
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: self.position,
                        delta,
                        ..ScrollEvent::default()
                    }),
                    cx,
                );
            }
        }
    }
}

fn prepare_batches(case: Case, fixture: &Fixture, cx: &mut BenchAppContext) -> [Vec<u8>; 2] {
    match case {
        Case::Output(rows) => [logs(rows, 'A'), logs(rows, 'B')],
        Case::OutputGrid => [logs(1, 'A'), logs(1, 'B')],
        Case::Overview(history) => {
            fixture.populate_overview(history);
            fixture.inspect(|driver, window, cx| driver.command(Builtin::TabOverview, window, cx));
            cx.run_until_idle();
            let painted = fixture
                .root
                .read_with(cx, Workspace::take_tab_preview_paints);
            assert_eq!(painted.len(), 16, "expected 16 visible previews");

            [logs(1, 'A'), logs(1, 'B')]
        }
        Case::Typing | Case::TypingGrid | Case::Scroll => [Vec::new(), Vec::new()],
    }
}

pub(super) fn measure(case: Case, cx: &mut BenchAppContext) {
    let fixture = Fixture::open(cx);
    let driver = &fixture.driver;
    if matches!(case, Case::TypingGrid | Case::OutputGrid) {
        fixture.populate_grid();
    }

    let state = fixture.state();
    let pane = state.focus.expect("input target");
    let output_tab = state.tab;
    let initial = state
        .panes
        .iter()
        .find(|item| item.id == pane)
        .expect("focused pane");
    let siblings = fixture.inspect(|driver, _, cx| {
        state
            .panes
            .iter()
            .filter(|item| item.id != pane)
            .map(|item| (item.id, driver.screen(item.id, cx).expect("sibling frame")))
            .collect::<Vec<_>>()
    });
    let position = initial.terminal.expect("terminal bounds").center();
    let batches = prepare_batches(case, &fixture, cx);

    let input = Update {
        case,
        position,
        batches,
    };
    let focused = fixture.state().tab;
    let mut steps = 0;
    let mut previous = None;
    cx.bench_renderer(fixture.root.clone(), |_, window, cx| {
        let frame = driver.screen(pane, cx).expect("previous terminal frame");
        if let Some(last) = &previous {
            assert!(
                !Arc::ptr_eq(last, &frame),
                "{case} did not produce a frame at step {steps}"
            );
        }

        previous = Some(frame);
        input.step(driver, pane, steps, window, cx);
        steps += 1;
    });

    assert!(steps > 0, "no {case} iteration ran");
    if matches!(case, Case::Overview(_)) {
        let painted = fixture
            .root
            .read_with(cx, Workspace::take_tab_preview_paints);
        let count = painted.get(&output_tab).copied().unwrap_or_default();
        assert!(
            count >= u64::try_from(steps).expect("iteration count"),
            "output was not painted"
        );
    }

    fixture.inspect(|driver, window, cx| {
        let frame = driver.screen(pane, cx).expect("last terminal frame");
        assert!(
            !Arc::ptr_eq(&frame, &previous.expect("previous frame")),
            "lost final {case}"
        );
        for (id, previous) in siblings {
            let frame = driver.screen(id, cx).expect("sibling survived input");
            assert!(Arc::ptr_eq(&frame, &previous), "unrelated terminal changed");
        }
        let text = frame.grid_text();
        match case {
            Case::Typing | Case::TypingGrid => {
                let expected = if steps % 2 == 1 { "$ x" } else { "$" };
                assert_eq!(text.lines().next_back(), Some(expected), "wrong final echo");
            }
            Case::OutputGrid => verify_rows(&text, 1, steps, initial.grid.rows),
            Case::Output(rows) => verify_rows(&text, rows, steps, initial.grid.rows),
            Case::Overview(_) => {
                verify_rows(&text, 1, steps, initial.grid.rows);
                let state = driver.state(window, cx);
                assert!(state.overview, "background output closed the overview");
                assert_eq!(state.tab, focused, "background output stole focus");
            }
            Case::Scroll => {
                let (top, bottom) = driver.scroll_position(pane, cx).expect("scroll state");
                assert!(bottom > 0, "expected scrollback");
                assert_eq!(
                    top == bottom,
                    steps.is_multiple_of(2),
                    "scroll did not reverse"
                );
            }
        }
    });
}
