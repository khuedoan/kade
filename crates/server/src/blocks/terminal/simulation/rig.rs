//! Drive the production pane directly. The test controls frame delivery, PTY capacity, and time.

use crate::blocks::terminal::{
    self, CaptureRange, Exit, Frame, Job, OUTPUT_QUEUE, Output, Pane, Plain, Registration, Request,
    TerminalProcess, ViewStart, ViewerInput,
};
use anyhow::Result;
use kade_config::key::input as named_key;
use kade_protocol::api::block::CaptureFormat;
use kade_protocol::frame;
use kade_protocol::terminal::{
    Address, AttachMode, AttachRequest, Claim, Decoder, Event as TerminalEvent, FOCUS_REPORT,
    FocusMode, GridSize, INTENT, Input, PaneControlStatus, USER_INPUT, ViewInput,
};
use kade_session::Lifecycle;
use kade_session::terminal::Grid;
use portable_pty::{MasterPty, PtySize};
use std::io::{self, Read, Write};
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{array, mem};

#[derive(Debug)]
enum Pty {
    Ready,
    RejectResize,
}

impl MasterPty for Pty {
    fn resize(&self, _: PtySize) -> Result<()> {
        match self {
            Self::Ready => Ok(()),
            Self::RejectResize => anyhow::bail!("PTY rejected size"),
        }
    }

    fn get_size(&self) -> Result<PtySize> {
        unreachable!()
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>> {
        unreachable!()
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>> {
        unreachable!()
    }

    fn process_group_leader(&self) -> Option<i32> {
        None
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        None
    }

    fn tty_name(&self) -> Option<PathBuf> {
        None
    }
}

pub(super) struct Host {
    pub pane: Pane,
    shell: TerminalProcess,
    pub writes: Writes,
}

pub(super) struct Writes(Receiver<terminal::PtyInput>);

impl Writes {
    pub(super) fn try_recv(&self) -> Result<Vec<u8>, mpsc::TryRecvError> {
        loop {
            if let Some(bytes) = self.0.try_recv()?.into_bytes() {
                return Ok(bytes);
            }
        }
    }
}

pub(super) struct Link {
    pub(super) delivery: terminal::Delivery,
    pub id: u64,
    pub initial: Vec<u8>,
    pub output: flume::Receiver<Frame>,
}

fn held_input(host: &Host, action: &str, owner: u64, observer: u64) -> ViewerInput {
    use kade_protocol::terminal::{Intent, KeyAction};
    let mut key = named_key("enter", KeyAction::Press).unwrap();
    let (kind, bytes) = match action {
        "raw" | "observer" => (
            USER_INPUT,
            host.pane.block.engine().unwrap().encode_key(&key).unwrap(),
        ),
        "text" => (USER_INPUT, b"x\r\n".to_vec()),
        _ => {
            match action {
                "press" => (),
                "modified" => key.modifiers = 4,
                "release" => key.action = KeyAction::Release,
                "repeat" => key.action = KeyAction::Repeat,
                _ => panic!("unknown held input: {action}"),
            }
            (
                INTENT,
                serde_json::to_vec(&ViewInput::from(Intent::Key(key))).unwrap(),
            )
        }
    };
    ViewerInput {
        id: if action == "observer" {
            observer
        } else {
            owner
        },
        kind,
        bytes,
        accepted: mpsc::sync_channel(1).0,
    }
}

#[test]
fn lean_hold_traces() {
    let traces = include_str!("../../../../tests/fixtures/hold.tsv");
    assert_eq!(traces.lines().count(), 44);

    for (line, linefeed) in traces
        .lines()
        .flat_map(|line| [(line, false), (line, true)])
    {
        let mut fields = line.split('\t');
        let [job, millis, code, held] = array::from_fn(|_| fields.next().unwrap());

        let mut host = Host::new(1);
        host.shell.job = Some(match job {
            "foreground" => Job::Foreground,
            "detached" => Job::Detached,
            "kept" => Job::KeepOpen,
            _ => panic!("Unknown job in {line}"),
        });

        let owner = host.attach(AttachMode::Active);
        let other = host.attach(AttachMode::Watch);
        host.send(owner.id, Input::ClaimControl(Claim::Take, [1; 16]));

        if linefeed {
            host.step(Request::Output(Output::Display(
                b"\x1b[20h".as_slice().into(),
            )));
        }
        let code = code.parse().unwrap();
        host.step(Request::ChildExited(Exit {
            code,
            writers_remain: false,
            elapsed: Duration::from_millis(millis.parse().unwrap()),
        }));
        host.step(Request::Output(Output::Display(b"final".as_slice().into())));
        let result = host
            .pane
            .step(Request::OutputClosed, &host.shell, &mut Plain, &|_| {});

        assert_eq!(
            result.is_continue(),
            held.parse::<bool>().unwrap(),
            "{line}"
        );
        assert_eq!(host.shell.exit_status().wait(Duration::ZERO), Some(code));
        for step in fields {
            let (action, visible) = step.split_once(':').unwrap();
            let input = held_input(&host, action, owner.id, other.id);
            let outcome =
                host.pane
                    .step(Request::InputBytes(input), &host.shell, &mut Plain, &|_| {});
            assert_eq!(
                outcome.is_continue(),
                visible.parse::<bool>().unwrap(),
                "{line} at {step}"
            );
        }

        let finished = host
            .shell
            .finished()
            .expect("command completed before dismissal");
        let text = finished
            .capture(CaptureFormat::Text, CaptureRange::History)
            .unwrap();

        assert_eq!(str::from_utf8(text).unwrap().trim_end(), "final", "{line}");
        assert_eq!(finished.code, code);
        host.assert_no_write();
    }
}

#[test]
fn lean_worker_traces() {
    let traces: Vec<_> = include_str!("../../../../tests/fixtures/worker.txt")
        .lines()
        .collect();
    assert_eq!(traces.len(), 125 * 6);
    for trace in traces.as_chunks::<6>().0 {
        let mut host = Host::new(1);
        host.shell.job = Some(Job::KeepOpen);
        let viewer = host.attach(AttachMode::Active);
        host.send(viewer.id, Input::SnapshotApplied);
        for line in trace {
            let [event, writable, resize, code, expected]: [&str; 5] = line
                .split_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            match event {
                "fail" => {
                    host.writes = Writes(mpsc::sync_channel(1).1);
                    host.step(Request::Wake);
                }
                "eof" => host.step(Request::OutputClosed),
                "A" | "B" | "C" => {
                    host.step(Request::Output(Output::Display(event.as_bytes().into())));
                }
                _ => host.step(Request::ChildExited(Exit {
                    code: event.strip_prefix("exit").unwrap().parse().unwrap(),
                    writers_remain: false,
                    elapsed: Duration::ZERO,
                })),
            }

            let finished = host.shell.finished();
            assert_eq!(
                finished.as_ref().map(|job| job.code),
                (code != "-").then(|| code.parse().unwrap()),
                "{trace:?} at {line}"
            );
            let bytes = match finished {
                Some(job) => job
                    .capture(CaptureFormat::Text, CaptureRange::History)
                    .unwrap()
                    .to_vec(),
                None => host
                    .pane
                    .block
                    .capture(CaptureFormat::Text, CaptureRange::History)
                    .unwrap(),
            };
            assert_eq!(
                format!("[{}]", str::from_utf8(&bytes).unwrap().trim_end()),
                expected,
                "{trace:?} at {line}"
            );

            let writable = writable.parse::<bool>().unwrap();
            let mut wanted = GridSize::from(host.pane.block.grid);
            wanted.columns += 1;
            host.send(viewer.id, Input::Fit(wanted.try_into().unwrap()));
            assert_eq!(
                GridSize::from(host.pane.block.grid) == wanted,
                resize.parse::<bool>().unwrap(),
                "{trace:?} at {line}"
            );
            assert_eq!(
                host.send_command(b"x").is_ok(),
                writable,
                "{trace:?} at {line}"
            );
            assert_eq!(
                host.writes.try_recv().is_ok(),
                writable,
                "{trace:?} at {line}"
            );
            host.send(viewer.id, Input::UserBytes(vec![b'x']));
            assert_eq!(
                host.writes.try_recv().is_ok(),
                writable,
                "{trace:?} at {line}"
            );
            assert!(!viewer.output.is_disconnected(), "{trace:?} at {line}");
        }
    }
}

#[test]
fn lean_completion_traces() {
    let job = || {
        let mut host = Host::new(1);
        host.shell.job = Some(Job::KeepOpen);
        host
    };

    let mut host = job();
    let traces = include_str!("../../../../tests/fixtures/completion.tsv");
    assert_eq!(traces.lines().count(), 54);

    for line in traces.lines() {
        let [writers, event, expected_code, expected_text]: [&str; 4] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let request = match event.split_once(':') {
            Some(("exit", code)) => Request::ChildExited(Exit {
                code: code.parse().unwrap(),
                writers_remain: writers.parse().unwrap(),
                elapsed: Duration::ZERO,
            }),
            Some(("output", text)) => Request::Output(Output::Display(text.as_bytes().into())),
            None if event == "eof" => Request::OutputClosed,
            _ => panic!("Invalid trace event: {event}"),
        };

        host.step(request);

        let expected = (expected_code != "-").then(|| expected_code.parse().unwrap());
        assert_eq!(
            host.shell.exit_status().wait(Duration::ZERO),
            expected,
            "{line}"
        );

        let finished = host.shell.finished();
        let text = finished.as_ref().map(|result| {
            let bytes = result
                .capture(CaptureFormat::Text, CaptureRange::History)
                .unwrap();
            str::from_utf8(bytes).unwrap().trim_end()
        });
        assert_eq!(
            text,
            (expected_text != "-").then_some(expected_text),
            "{line}"
        );

        if expected_text != "-" {
            host = job();
        }
    }
}

#[test]
fn queued_close_discards_viewer_input_and_stops_commands_until_undo() {
    let mut host = Host::new(1);
    let viewer = host.attach(AttachMode::Active);
    let hide = |hidden| Request::SetHidden(hidden, mpsc::sync_channel(1).0);
    host.step(hide(true));
    assert!(matches!(
        host.send_command(b"closed"),
        Err(terminal::Error::Closed)
    ));
    host.step(hide(false));
    host.send(viewer.id, Input::Bytes(b"old viewer".to_vec()));
    host.assert_no_write();
    host.send_command(b"restored").unwrap();
    assert_eq!(host.writes.try_recv().unwrap(), b"restored");
}

pub(super) fn reconnect(decoder: &Decoder) -> ViewStart {
    let process = Address::decode(&[1; 48]).unwrap();
    let request = decoder
        .reconnect_request(process, "main")
        .unwrap_or(AttachRequest::Open {
            address: Address::Bound(process),
            mode: AttachMode::Watch,
            name: "main",
        });
    let bytes = request.encode();
    let received = AttachRequest::decode(&bytes).unwrap();
    assert_eq!(received.address(), Address::Bound(process));
    assert_eq!(received.name(), "main");
    received.into()
}

impl Host {
    pub(super) fn send_command(&mut self, bytes: &[u8]) -> terminal::Result<()> {
        use crate::blocks::terminal::command::{Command, CommandInput};
        let (reply, result) = mpsc::sync_channel(1);
        self.step(Request::Command(Command::Send(
            CommandInput::Bytes(bytes.to_vec()),
            reply,
        )));
        result.try_recv().unwrap()
    }

    #[track_caller]
    pub(super) fn assert_no_write(&self) {
        assert_eq!(self.writes.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    pub(super) fn new(generation: u8) -> Self {
        let (input, writes) = mpsc::sync_channel(1);
        let size = GridSize::INITIAL;
        let (inbox, _) = terminal::Inbox::new();
        let shell = TerminalProcess::new(
            inbox.requests(),
            1,
            Grid::INITIAL,
            None,
            UnixStream::pair().unwrap().0,
        );
        let pane = Pane::new(
            Box::new(Pty::Ready),
            input,
            size.try_into().unwrap(),
            [generation; 16],
            None,
        );

        Self {
            pane,
            shell,
            writes: Writes(writes),
        }
    }

    pub(super) fn step(&mut self, request: Request) {
        assert!(
            self.pane
                .step(request, &self.shell, &mut Plain, &|_| {})
                .is_continue()
        );
    }

    pub(super) fn attach(&mut self, mode: AttachMode) -> Link {
        let (start, receive) = self.subscribe(mode.into());
        Link::encode(start, receive)
    }

    pub(super) fn reconnect(&mut self, decoder: &Decoder) -> Link {
        let view = reconnect(decoder);
        assert_eq!(
            view,
            ViewStart::Screen {
                mode: FocusMode::Watch,
                position: decoder.position()
            }
        );
        let (start, receive) = self.subscribe(view);
        Link::encode(start, receive)
    }

    fn subscribe(&mut self, start: ViewStart) -> (terminal::Initial, flume::Receiver<Frame>) {
        let (output, receive) = flume::bounded(OUTPUT_QUEUE);
        let (reply, response) = mpsc::sync_channel(1);
        self.step(Request::Attach(Registration {
            start,
            output,
            drained: mpsc::channel().1,
            reply,
        }));

        (response.try_recv().unwrap().unwrap(), receive)
    }

    pub(super) fn status(&mut self) -> PaneControlStatus {
        let (tx, rx) = mpsc::sync_channel(1);
        self.step(Request::ControlStatus(tx));
        rx.try_recv().unwrap()
    }

    pub(super) fn input_bytes(&mut self, id: u64, op: u8, bytes: Vec<u8>) -> Receiver<()> {
        let (accepted, confirmation) = mpsc::sync_channel(1);
        self.step(Request::InputBytes(ViewerInput {
            id,
            kind: op,
            bytes,
            accepted,
        }));

        confirmation
    }

    pub(super) fn send(&mut self, id: u64, input: Input) {
        let mut wire = vec![];
        input.write(&mut wire).unwrap();

        let mut wire = wire.as_slice();
        while !wire.is_empty() {
            let (op, data) = frame::read_frame(&mut wire).unwrap();

            if matches!(op, b'i' | USER_INPUT | FOCUS_REPORT | INTENT) {
                let data = if op == INTENT {
                    frame::read_message(&mut wire, data).unwrap()
                } else {
                    data
                };
                let confirmation = self.input_bytes(id, op, data);
                assert_ne!(
                    confirmation.try_recv(),
                    Err(mpsc::TryRecvError::Empty),
                    "a blocked reader cannot send another frame"
                );
            } else {
                self.step(Request::Input(id, op, data));
            }
        }
    }
}

impl Link {
    fn encode(start: terminal::Initial, receive: flume::Receiver<Frame>) -> Self {
        let id = start.id;
        let delivery = start.delivery.clone();
        let mut initial = Vec::new();
        start.write(&mut initial, &receive).unwrap();

        Self {
            delivery,
            id,
            initial,
            output: receive,
        }
    }

    pub(super) fn receive(&mut self, decoder: &mut Decoder, limit: usize) -> Vec<TerminalEvent> {
        let mut bytes = mem::take(&mut self.initial);
        while let Ok(Frame(kind, data)) = self.output.try_recv() {
            frame::write_frame(&mut bytes, kind, &data).unwrap();
        }

        let mut wire = &bytes[..limit.min(bytes.len())];
        let mut events = Vec::new();
        while !wire.is_empty() {
            match frame::read_frame(&mut wire) {
                Ok((op, data)) => events.extend(decoder.receive(op, data).unwrap()),
                Err(e) if limit < bytes.len() && e.kind() == io::ErrorKind::UnexpectedEof => {
                    break;
                }
                Err(e) => panic!("{e}"),
            }
        }

        events
    }
}

#[test]
fn failed_resize_does_not_publish_the_size_and_retries_on_wake() {
    let mut host = Host::new(1);
    let viewer = host.attach(AttachMode::Active);
    host.send(viewer.id, Input::SnapshotApplied);
    let wanted = GridSize {
        columns: 132,
        rows: 43,
    };

    host.pane.lifecycle = Lifecycle::new(Box::new(Pty::RejectResize));
    host.send(viewer.id, Input::Fit(wanted.try_into().unwrap()));
    assert_eq!(GridSize::from(host.pane.block.grid), GridSize::INITIAL);
    assert!(!viewer.output.try_iter().any(|frame| frame.0 == b's'));

    host.pane.lifecycle = Lifecycle::new(Box::new(Pty::Ready));
    host.step(Request::Wake);
    assert_eq!(GridSize::from(host.pane.block.grid), wanted);
    let sizes: Vec<_> = viewer
        .output
        .try_iter()
        .filter(|frame| frame.0 == b's')
        .collect();
    assert_eq!(
        sizes,
        [Frame::new(
            b's',
            GridSize::encode(wanted.try_into().unwrap())
        )]
    );
}

#[test]
fn timeout_reports_a_stalled_controller_disconnect() {
    use std::cell::Cell;
    use std::time::Instant;

    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Watch);
    host.send(owner.id, Input::ClaimControl(Claim::Take, [1; 16]));
    let start = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
    host.pane
        .block
        .display(b"\x1b[?2026h".as_slice().into(), None, &|_| {}, start);
    let queue = &host.pane.block.viewers[0].output;
    while !queue.is_full() {
        queue.try_send(Frame::new(b'o', *b"x")).unwrap();
    }

    let lost = Cell::new(false);
    let result = host
        .pane
        .step(Request::Wake, &host.shell, &mut Plain, &|event| {
            if matches!(event, terminal::ProcessEvent::OwnerChanged(None)) {
                lost.set(true);
            }
        });
    assert!(result.is_continue());
    assert!(lost.get());
    assert!(owner.output.is_disconnected());
}

#[test]
fn output_eof_releases_the_final_frame_before_the_child_exits() {
    use kade_terminal::Emulator;
    let mut host = Host::new(1);
    let mut live = host.attach(AttachMode::Watch);
    let mut decoder = Decoder::default();
    let mut screen = Emulator::try_new().unwrap();
    host.step(Request::Output(Output::Display(
        b"\x1b[?2026hfinal".as_slice().into(),
    )));
    for event in live.receive(&mut decoder, usize::MAX) {
        screen.apply(event).unwrap();
    }
    assert!(screen.synchronized_output().unwrap());
    host.step(Request::OutputClosed);
    host.step(Request::OutputClosed);
    let events = live.receive(&mut decoder, usize::MAX);
    assert!(matches!(events.as_slice(), [TerminalEvent::Released]));
    for event in events {
        screen.apply(event).unwrap();
    }
    assert!(!screen.synchronized_output().unwrap());
    assert!(screen.screen().unwrap().grid_text().contains("final"));
}

#[test]
fn timed_out_output_reaches_live_resumed_and_late_viewers() {
    use kade_terminal::Emulator;
    use std::time::Instant;

    let mut host = Host::new(1);
    let mut live = host.attach(AttachMode::Watch);
    let mut decoder = Decoder::default();
    let mut screen = Emulator::try_new().unwrap();
    host.step(Request::Output(Output::Display(
        b"\x1b[?2026hfinal".as_slice().into(),
    )));
    for event in live.receive(&mut decoder, usize::MAX) {
        screen.apply(event).unwrap();
    }
    assert!(screen.synchronized_output().unwrap());
    let mut paused = Decoder::default();
    host.attach(AttachMode::Watch)
        .receive(&mut paused, usize::MAX);
    let due = Instant::now() + Duration::from_secs(1);
    host.pane.block.release_due(due);
    host.pane.block.release_due(due);
    let events = live.receive(&mut decoder, usize::MAX);
    assert!(matches!(events.as_slice(), [TerminalEvent::Released]));
    for event in events {
        screen.apply(event).unwrap();
    }
    assert!(!screen.synchronized_output().unwrap());

    let events = host.reconnect(&paused).receive(&mut paused, usize::MAX);
    assert!(matches!(
        events.as_slice(),
        [
            TerminalEvent::Resumed,
            TerminalEvent::Released,
            TerminalEvent::Program(_)
        ]
    ));
    assert_eq!(paused.position(), decoder.position());

    let mut late = Emulator::try_new().unwrap();
    for event in host
        .attach(AttachMode::Watch)
        .receive(&mut Decoder::default(), usize::MAX)
    {
        late.apply(event).unwrap();
    }
    assert!(!late.synchronized_output().unwrap());
    assert_eq!(late.screen().unwrap().grid_text().trim(), "final");
}

#[test]
fn held_exit_finishes_synchronized_output_for_live_and_late_viewers() {
    use kade_terminal::Emulator;

    let mut host = Host::new(1);
    host.shell.job = Some(Job::KeepOpen);
    let live = host.attach(AttachMode::Watch);
    host.step(Request::Output(Output::Display(
        b"\x1b[?2026hfinal".as_slice().into(),
    )));
    host.step(Request::ChildExited(Exit {
        code: 0,
        writers_remain: false,
        elapsed: Duration::ZERO,
    }));
    host.step(Request::OutputClosed);

    for mut link in [live, host.attach(AttachMode::Watch)] {
        let mut screen = Emulator::try_new().unwrap();
        for event in link.receive(&mut Decoder::default(), usize::MAX) {
            screen.apply(event).unwrap();
        }
        assert!(!screen.synchronized_output().unwrap());
        let text = screen.screen().unwrap().grid_text();
        assert!(text.contains("final"));
        assert!(text.contains("Press Enter to close"));
    }
}

#[test]
fn a_cell_size_change_reaches_every_viewer() {
    let mut host = Host::new(1);
    let owner = host.attach(AttachMode::Active);
    let watcher = host.attach(AttachMode::Watch);
    host.send(owner.id, Input::SnapshotApplied);
    let grid = host.pane.block.grid.with_cells(12, 23).unwrap();
    host.send(owner.id, Input::Fit(grid));
    assert_eq!(host.pane.block.grid, grid);
    for link in [owner, watcher] {
        let resized = Frame::new(b's', GridSize::encode(grid));
        assert!(link.output.try_iter().any(|frame| frame == resized));
    }
}

#[test]
fn delayed_snapshot_and_resume_each_deliver_live_bytes_once() {
    use kade_terminal::Emulator;

    let mut host = Host::new(1);
    let mut decoder = Decoder::default();
    let mut screen = Emulator::try_new().unwrap();
    for (before, after, expected) in [(b'A', b'B', "AB"), (b'C', b'D', "ABCD")] {
        host.step(Request::Output(Output::Display([before].into())));
        let view = reconnect(&decoder);
        assert!(
            matches!(view, ViewStart::Screen { position, .. } if position.is_some() == (before == b'C'))
        );
        let (start, receive) = host.subscribe(view);
        host.step(Request::Output(Output::Display([after].into())));
        let mut link = Link::encode(start, receive);
        for event in link.receive(&mut decoder, usize::MAX) {
            screen.apply(event).unwrap();
        }
        assert_eq!(screen.screen().unwrap().grid_text().trim(), expected);
        host.step(Request::Detach(link.id));
    }
}

#[test]
fn abandoned_snapshot_does_not_consume_a_viewer_slot() {
    let mut host = Host::new(1);
    let (reply, response) = mpsc::sync_channel(1);
    drop(response);
    let (output, _receive) = flume::bounded(OUTPUT_QUEUE);
    host.step(Request::Attach(Registration {
        start: AttachMode::Active.into(),
        output,
        drained: mpsc::channel().1,
        reply,
    }));
    assert!(host.pane.block.viewers.is_empty());
    assert_eq!(host.status().controller, None);
}
