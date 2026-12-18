//! Capture the initial screen and subscribe its viewer in the same worker turn.
//! Only this block advances the replay cursor and publishes the corresponding event.
mod initial;

use super::resume::Replay;
use super::viewers::PasteSlot;
use super::{
    ATTACHMENT_LIMIT, FRAME_LIMIT, Frame, ProcessEvent, Registration, Viewer, Writer, status,
};
pub(super) use initial::Initial;
use kade_protocol::api::block::{CaptureFormat, CaptureRange};
use kade_protocol::api::framing::MAX_RESPONSE_BYTES;
use kade_protocol::terminal::{CLIPBOARD_WRITE, GridSize, Position};
use kade_session::terminal::{Grid, TerminalEvent, flow};
use kade_terminal::{CellSize, Engine, EngineEvent, ExportError};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RAW_REPLAY_LIMIT: usize = 1024 * 1024;

pub(super) struct TerminalBlock {
    pub(super) grid: Grid,
    pub(super) viewers: VecDeque<Viewer>,
    pub(super) hidden: bool,
    pub(super) status: status::Status,
    terminal: Option<Engine>,
    hold_until: Option<Instant>,
    history: Option<Vec<u8>>,
    replay: Replay,
    next: u64,
}

impl TerminalBlock {
    pub(super) fn new(grid: Grid, generation: [u8; 16], term: Option<&str>) -> Self {
        let size = GridSize::from(grid);
        let (width, height) = grid.cells();
        let terminal = CellSize::new(width, height).and_then(|cells| {
            let mut engine = Engine::try_new(size, cells).ok()?;
            if let Some(term) = term {
                engine.set_terminfo_name(term).ok()?;
            }
            Some(engine)
        });

        Self {
            grid,
            terminal,
            hold_until: None,
            history: Some(Vec::new()),
            viewers: VecDeque::new(),
            hidden: false,
            status: status::Status::default(),
            next: 0,
            replay: Replay::new(generation),
        }
    }

    #[cfg(test)]
    pub(super) fn discard_screen(&mut self) {
        self.terminal = None;
    }

    pub(super) const fn engine(&self) -> Option<&Engine> {
        self.terminal.as_ref()
    }

    pub(super) fn capture(
        &self,
        format: CaptureFormat,
        range: CaptureRange,
    ) -> super::Result<Vec<u8>> {
        Ok(self
            .terminal
            .as_ref()
            .ok_or(super::Error::Screen)?
            .capture::<MAX_RESPONSE_BYTES>(format, range)?)
    }

    pub(super) fn finished_text(&self) -> Option<Result<Vec<u8>, ExportError>> {
        const CAPTURE_BUDGET: usize = 8 * 1024 * 1024;
        const FINISHED_LIMIT: usize = CAPTURE_BUDGET / super::RETAINED_JOBS;
        let terminal = self.terminal.as_ref()?;
        let text = |range| terminal.capture::<FINISHED_LIMIT>(CaptureFormat::Text, range);
        Some(match text(CaptureRange::History) {
            Err(ExportError::Limit) => text(CaptureRange::Screen),
            result => result,
        })
    }

    pub(super) fn register(&mut self, registration: Registration) {
        if self.hidden {
            super::respond(&registration.reply, Err(super::Error::Closed));
            return;
        }
        if self.viewers.len() >= ATTACHMENT_LIMIT {
            super::respond(&registration.reply, Err(super::Error::AttachmentLimit));
            return;
        }

        let id = self.next;
        self.next += 1;
        let initial = self.initial(id, registration.start);
        let can_resize = initial.can_resize();
        let start = initial.start(Position(self.replay.position()));

        let delivery = initial.delivery.clone();
        if registration.reply.send(Ok(initial)).is_ok() {
            self.viewers.push_back(Viewer {
                start,
                applied: None,
                delivery,
                id,
                plain: registration.start == super::ViewStart::Plain,
                focus: registration.start.focus(),
                size: None,
                sizing: super::sizing::Policy::Passive,
                can_resize,
                control: None,
                control_watch: None,
                input_rejected: false,
                paste: PasteSlot::default(),
                output: registration.output,
                drained: registration.drained,
            });
        }
    }

    pub(super) fn published(&self, viewer: &Viewer) -> Option<u64> {
        self.replay
            .position()
            .distance_from(viewer.start.0)
            .map(|n| n as u64)
    }

    pub(super) fn current_input(&self, id: u64, applied: u64) -> bool {
        self.viewers
            .iter()
            .find(|v| v.id == id)
            .is_some_and(|viewer| {
                self.published(viewer).is_some_and(|published| {
                    flow::admits(
                        applied,
                        viewer.delivery.issued(),
                        published,
                        super::OUTPUT_QUEUE as u64,
                    )
                })
            })
    }

    fn publish(&mut self, change: TerminalEvent) {
        let resized = matches!(change, TerminalEvent::Resized(_));
        let frame = Frame::from(change.clone());
        self.replay.push(change);
        self.viewers
            .retain(|viewer| (resized && viewer.plain) || viewer.publish(frame.clone()));
    }

    pub(super) fn broadcast_status(&mut self, bytes: Arc<[u8]>) {
        Self::live_event(&mut self.viewers, &Frame::new(b'm', bytes));
    }

    fn live_event(viewers: &mut VecDeque<Viewer>, frame: &Frame) {
        viewers.retain(|viewer| viewer.plain || viewer.publish(frame.clone()));
    }

    pub(super) fn resize(&mut self, grid: Grid, cells: CellSize, replies: Option<&mut Writer>) {
        let wanted = GridSize::from(grid);
        self.grid = grid;

        let Some(mut engine) = self.terminal.take() else {
            self.publish(TerminalEvent::Resized(grid));
            return;
        };
        {
            let resized = engine.resize(wanted, cells);
            self.publish(TerminalEvent::Resized(grid));
            let Ok(events) = resized else {
                return;
            };
            if let Some(writer) = replies {
                for reply in events {
                    writer.reply(reply);
                }
            }
        }
        if !engine.holds_output() {
            self.hold_until = None;
        }
        self.terminal = Some(engine);
    }

    pub(super) fn output_timeout(&self, limit: Duration) -> Duration {
        self.hold_until.map_or(limit, |deadline| {
            limit.min(deadline.saturating_duration_since(Instant::now()))
        })
    }

    pub(super) fn release_due(&mut self, now: Instant) {
        if self.hold_until.is_some_and(|deadline| deadline <= now) {
            self.release_output();
        }
    }

    pub(super) fn release_output(&mut self) {
        if self.hold_until.take().is_some()
            && let Some(engine) = &mut self.terminal
            && engine.release_output().is_ok()
        {
            self.history = None;
            self.publish(TerminalEvent::Released);
        }
    }

    pub(super) fn display(
        &mut self,
        display: Arc<[u8]>,
        mut replies: Option<&mut Writer>,
        report: &impl Fn(ProcessEvent<'_>),
        now: Instant,
    ) {
        if let Some(terminal) = &mut self.terminal {
            for event in terminal.feed(&display) {
                match event {
                    EngineEvent::Reply(reply) => {
                        if let Some(writer) = &mut replies {
                            writer.reply(reply);
                        }
                    }
                    EngineEvent::RenderHold(true) => {
                        self.hold_until.get_or_insert(now + Duration::from_secs(1));
                    }
                    EngineEvent::RenderHold(false) => self.hold_until = None,
                    EngineEvent::ClipboardWrite(text) => Self::live_event(
                        &mut self.viewers,
                        &Frame::new(CLIPBOARD_WRITE, text.as_bytes()),
                    ),
                    EngineEvent::Bell => report(ProcessEvent::Bell),
                    EngineEvent::Notice(notice) => report(ProcessEvent::Notice(&notice)),
                    EngineEvent::Progress(value) => report(ProcessEvent::Progress(value)),
                    EngineEvent::Title(title) => report(ProcessEvent::Title(&title)),
                    EngineEvent::Directory(pwd) => report(ProcessEvent::Pwd(&pwd)),
                }
            }
        }

        if let Some(retained) = &mut self.history {
            if retained.len() + display.len() <= RAW_REPLAY_LIMIT {
                retained.extend_from_slice(&display);
            } else {
                self.history = None;
            }
        }

        if !display.is_empty() {
            debug_assert!(
                display.len() <= FRAME_LIMIT,
                "PTY reader sent an oversized frame"
            );
            self.publish(TerminalEvent::Output(display));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lean_output_deadlines() {
        let traces = include_str!("../../../../terminal/tests/fixtures/frames.txt");
        for trace in traces.split("reset\n").skip(1) {
            let mut block =
                TerminalBlock::new(GridSize::INITIAL.try_into().unwrap(), [1; 16], None);
            let start = Instant::now();
            for line in trace.lines() {
                let mut fields = line.split_ascii_whitespace();
                let millis = fields.next().unwrap().parse().unwrap();
                let bytes: &[u8] = match fields.next().unwrap() {
                    "begin" => b"\x1b[?2026h",
                    "end" => b"\x1b[?2026l",
                    "restart" => b"\x1b[?2026l\x1b[?2026h",
                    "write" => b"x",
                    "eof" => {
                        block.release_output();
                        b""
                    }
                    other => panic!("unexpected command {other}"),
                };
                let expected = match fields.next().unwrap() {
                    "release" => None,
                    due => Some(start + Duration::from_millis(due.parse().unwrap())),
                };
                let now = start + Duration::from_millis(millis);
                if !bytes.is_empty() {
                    block.display(bytes.into(), None, &|_| {}, now);
                }
                block.release_due(now);
                assert_eq!(block.hold_until, expected, "{line} in {trace}");
            }
        }
    }
}
