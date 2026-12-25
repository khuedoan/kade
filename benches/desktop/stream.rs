//! Keep the UI interactive while the bounded host channel fills and drains.

use super::fixture::{self, Fixture};
use gpui::{App, BenchAppContext, Task, Window};
use kade_desktop::scene::{GridSize, HostEvent, HostStream, Input, TerminalEvent};
use kade_protocol::terminal::{CURSOR, Decoder, INITIAL_SIZE, Position};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{fmt, thread};

#[derive(Clone, Copy, Debug)]
pub(super) enum Case {
    Live,
    Replay,
}

pub(super) const CASES: [Case; 2] = [Case::Live, Case::Replay];

impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

const ROWS: u16 = 32;

struct Batch {
    source: HostStream,
    events: Vec<TerminalEvent>,
}

impl Batch {
    fn new(source: HostStream, case: Case, grid: GridSize) -> Self {
        assert!(grid.rows > ROWS, "expected room for every marker");
        let mut decoder = Decoder::default();
        let mut events = Vec::new();
        let mut receive = |opcode, bytes| {
            let event = decoder
                .receive(opcode, bytes)
                .expect("valid terminal record")
                .expect("complete terminal record");
            events.push(event);
        };

        if matches!(case, Case::Replay) {
            let position = Position::new([1; 16], 0);
            receive(CURSOR, position.encode().to_vec());
            receive(
                INITIAL_SIZE,
                GridSize::encode(grid.try_into().expect("valid replay grid")).to_vec(),
            );
        }

        let opcode = match case {
            Case::Live => b'o',
            Case::Replay => b'j',
        };
        for row in 1..=ROWS {
            let line = format!(
                "\x1b[{row};1H\x1b[2K\x1b[32mdone\x1b[0m job-{row:02}  crates/terminal/src/screen.rs"
            );
            receive(opcode, line.into_bytes());
        }

        if matches!(case, Case::Replay) {
            receive(b'r', Vec::new());
        }
        receive(b'o', b"\x1b[H".to_vec());

        Self { source, events }
    }

    async fn publish(self) {
        for event in self.events {
            self.source
                .send(HostEvent::Terminal(event))
                .await
                .expect("desktop event queue");
        }
    }
}

struct Stream<'bench, 'measurement> {
    case: Case,
    fixture: Fixture<'bench, 'measurement>,
    batch: Option<Batch>,
    producer: Option<Task<()>>,
    done: Arc<AtomicBool>,
}

impl Stream<'_, '_> {
    fn advance(&mut self, turn: u64, window: &mut Window, cx: &mut App) {
        let driver = &self.fixture.driver;
        match turn {
            0 => {
                let batch = self.batch.take().expect("one producer per session");
                self.producer = Some(cx.background_executor().spawn(batch.publish()));
                fixture::press("ctrl-shift-f", window, cx);
                assert_eq!(
                    driver.state(window, cx).find.as_deref(),
                    Some(""),
                    "Find did not open under load"
                );
            }
            1 => {
                fixture::press("j", window, cx);
                assert_eq!(
                    driver.state(window, cx).find.as_deref(),
                    Some("j"),
                    "missed key under load"
                );
            }
            2 => {
                fixture::press("escape", window, cx);
                assert_eq!(
                    driver.state(window, cx).find,
                    None,
                    "Find did not close under load"
                );
            }
            _ => {
                if self.producer.as_ref().is_some_and(Task::is_ready)
                    && let Some(frame) = driver.screen(self.fixture.first, cx)
                    && frame
                        .cursor
                        .is_some_and(|cursor| cursor.column == 0 && cursor.row == 0)
                {
                    self.done.store(true, Ordering::Release);
                }
            }
        }
    }
}

impl Drop for Stream<'_, '_> {
    fn drop(&mut self) {
        if thread::panicking() {
            return;
        }

        self.fixture.inspect(|driver, _, cx| {
            let frame = driver.screen(self.fixture.first, cx).expect("final frame");
            let inputs = driver
                .drain(self.fixture.first, cx)
                .expect("terminal input");
            let acknowledgements = inputs
                .iter()
                .filter(|input| matches!(input, Input::SnapshotApplied))
                .count();
            let expected = usize::from(matches!(self.case, Case::Replay));
            assert_eq!(
                acknowledgements, expected,
                "unexpected replay acknowledgement"
            );

            let text = frame.grid_text();
            let rows = text
                .lines()
                .filter(|line| line.starts_with("done "))
                .collect::<Vec<_>>();
            assert_eq!(rows.len(), usize::from(ROWS), "missing or duplicate output");

            for (row, actual) in (1..=ROWS).zip(rows) {
                assert_eq!(
                    actual.trim_end(),
                    format!("done job-{row:02}  crates/terminal/src/screen.rs"),
                    "stale or reordered job output"
                );
            }
        });
    }
}

pub(super) fn measure(case: Case, cx: &mut BenchAppContext) {
    cx.bench_renderer_session(
        Duration::from_secs(2),
        |cx| {
            let fixture = Fixture::open(cx);
            let source = cx.read(|cx| {
                fixture
                    .driver
                    .source(fixture.first, cx)
                    .expect("terminal stream")
            });
            let batch = Batch::new(source, case, fixture.state().panes[0].grid);
            let window = fixture.window.into();
            let done = Arc::new(AtomicBool::new(false));
            let stream = Stream {
                case,
                fixture,
                batch: Some(batch),
                producer: None,
                done: Arc::clone(&done),
            };
            (stream, window, done)
        },
        Stream::advance,
    );
}
