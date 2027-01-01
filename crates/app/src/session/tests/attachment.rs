//! Cut a real Ghostty screen, history or replay at each point in the Lean traces.

mod control;

use crate::connection::Host;
use crate::session::{self, Event, InputSender, PaneEvent};
use anyhow::{Context as _, Result, ensure};
use async_channel::Receiver;
use kade_client::host::{ATTACH_TIMEOUT, Registration};
use kade_client::terminal::viewer::{self, ApplyError};
use kade_client::terminal::{InputError, Opening};
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_protocol::terminal::{self, FocusMode, GridSize, Input, Position};
use kade_terminal::{CellSize, Emulator, Engine, Update};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::{iter, thread};
use tempfile::TempDir;

struct Snapshot {
    bytes: Vec<u8>,
    records: Vec<(usize, u8)>,
}

impl Snapshot {
    fn try_new() -> Result<Self> {
        let mut terminal = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
        for line in 0..1500 {
            drop(terminal.feed(format!("history {line}\r\n").as_bytes()));
        }

        let bytes = terminal.snapshot()?;
        let records = terminal::snapshot_spans(&bytes).context("snapshot format")?;
        assert_eq!(records[0].1, b'r');
        assert_eq!(records[1].1, b'p');
        assert_eq!(records.last().unwrap().1, b'd');

        Ok(Self { bytes, records })
    }

    fn record(&self, stream: &mut UnixStream, index: usize) -> Result<()> {
        let start = if index == 0 {
            1
        } else {
            self.records[index - 1].0
        };
        let (end, op) = self.records[index];

        for bytes in self.bytes[start..end].chunks(FRAME_LIMIT) {
            frame::write_frame(stream, b'k', bytes)?;
        }

        Ok(frame::write_frame(stream, op, &[])?)
    }

    fn send(&self, stream: &mut UnixStream, action: u8) -> Result<usize> {
        match action {
            b'-' => return Ok(0),
            b'k' => {
                frame::write_frame(stream, b'k', &self.bytes[..1])?;
                return Ok(0);
            }
            b'r' => self.record(stream, 0)?,
            b'p' => self.record(stream, 1)?,
            b'd' => {
                for index in 2..self.records.len() {
                    self.record(stream, index)?;
                }

                return Ok(self.records.len() - 2);
            }
            b'j' => frame::write_frame(stream, b'j', b"replayed")?,
            b't' => frame::write_frame(stream, b'r', &[])?,
            b'o' => frame::write_frame(stream, b'o', b"live")?,
            b's' => frame::write_frame(stream, b's', &[0, 24, 0, 80, 0, 9, 0, 19])?,
            b'm' => frame::write_frame(stream, b'm', b"{}")?,
            _ => panic!("unknown action {action}"),
        }

        Ok(1)
    }
}

#[test]
fn lean_reconnect_traces() -> Result<()> {
    let snapshot = Snapshot::try_new()?;

    for trace in include_str!("../../../tests/fixtures/attachment.tsv").lines() {
        let (frames, request) = trace.split_once('\t').unwrap();
        disconnect(&snapshot, frames, request)
            .with_context(|| format!("disconnect after {trace}"))?;
    }

    Ok(())
}

struct Attached {
    _dir: TempDir,
    listener: UnixListener,

    input: InputSender,
    client: Emulator,
    events: Receiver<Event>,
    position: Position,
}

fn acknowledge_process(stream: &mut UnixStream) -> Result<Option<Position>> {
    let (kind, payload) = frame::read_frame(stream)?;
    assert_eq!(kind, terminal::BOUND);
    let request = terminal::AttachRequest::decode(&payload)?;
    let expected = terminal::Address::Bound(terminal::Address::decode(&[1; 48])?);
    assert_eq!(request.address(), expected);
    assert_eq!(request.name(), "main");
    let position = match request {
        terminal::AttachRequest::Open { mode, .. } => {
            assert_eq!(mode, terminal::AttachMode::Watch);
            None
        }
        terminal::AttachRequest::Resume { request, .. } => {
            assert_eq!(request.mode, FocusMode::Watch);
            Some(request.position)
        }
    };
    frame::write_frame(stream, terminal::BOUND, &[1; 48])?;
    Ok(position)
}

impl Attached {
    fn open() -> Result<(Self, UnixStream)> {
        Self::open_with(|_| Ok(()))
    }

    fn open_with(capture: impl FnOnce(&UnixStream) -> Result<()>) -> Result<(Self, UnixStream)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("tty.sock");
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;

        let host = Host::directory(dir.path()).expect("workspace directory");
        let (tx, events) = async_channel::unbounded();
        let stream = UnixStream::connect(path)?;
        capture(&stream)?;
        let (input, driver) = viewer::channel(crate::test_pane(1));
        let viewer = input.viewer();
        thread::spawn(move || {
            let opened = Opening::watch(terminal::Address::Lookup, "main")
                .and_then(|opening| opening.unix(stream, ATTACH_TIMEOUT))
                .expect("test connection");
            driver.registered(&host, "main", Registration::Started(opened), |event| {
                tx.send_blocking(Event::Pane(viewer.clone(), event)).is_ok()
            });
        });
        let client = Emulator::try_new()?;
        let position = Position::new([7; 16], 5);

        let mut first = super::accept(&listener)?;
        assert_eq!(
            frame::read_frame(&mut first)?,
            (
                terminal::BOUND,
                terminal::Address::Lookup
                    .open(terminal::AttachMode::Watch, "main")
                    .encode()
            )
        );
        frame::write_frame(&mut first, terminal::BOUND, &[1; 48])?;
        frame::write_frame(&mut first, terminal::CURSOR, &position.encode())?;

        let mut link = Self {
            _dir: dir,
            listener,
            input,
            client,
            events,
            position,
        };
        assert!(!link.next(&mut first)?);

        Ok((link, first))
    }

    fn accept_watch(&self) -> Result<UnixStream> {
        let mut stream = super::accept(&self.listener)?;
        assert_eq!(acknowledge_process(&mut stream)?, None);
        frame::write_frame(&mut stream, terminal::CURSOR, &self.position.encode())?;
        Ok(stream)
    }

    fn exit(self, mut stream: UnixStream) -> Result<()> {
        frame::write_frame(&mut stream, b'x', &[])?;
        assert!(matches!(
            super::receive(&self.events)?,
            Event::Pane(_, PaneEvent::Exited)
        ));
        Ok(())
    }

    fn next(&mut self, peer: &mut UnixStream) -> Result<bool> {
        self.apply(super::receive(&self.events)?, peer)
    }

    fn apply(&mut self, event: Event, peer: &mut UnixStream) -> Result<bool> {
        let Event::Pane(viewer, PaneEvent::Terminal { generation, event }) = event else {
            anyhow::bail!("expected terminal data");
        };
        ensure!(viewer.active_pane() == Some(crate::test_pane(1)));
        let result = self
            .input
            .apply(generation, event, |record| self.client.apply(record));
        match result {
            Ok(update @ (Update::Ready | Update::ReplayReady)) => {
                assert_eq!(
                    frame::read_frame(peer)?,
                    (terminal::VIEW_PROGRESS, 0_u64.to_be_bytes().to_vec())
                );
                if matches!(update, Update::ReplayReady) {
                    assert_eq!(frame::read_frame(peer)?, (b'g', vec![]));
                }
                Ok(true)
            }
            Ok(_) | Err(ApplyError::Input(InputError::Connecting)) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }

    fn interrupt(&mut self, stream: UnixStream) -> Result<bool> {
        drop(stream);
        assert!(matches!(
            super::receive(&self.events)?,
            Event::Pane(_, PaneEvent::Reconnecting)
        ));
        Ok(self.input.interrupt())
    }
}

#[test]
fn closing_before_the_first_screen_discards_typeahead() -> Result<()> {
    let (mut link, mut peer) = Attached::open()?;
    link.input
        .try_send(Input::UserBytes(b"early".to_vec()))
        .unwrap();
    drop(link.input);
    assert_eq!(frame::read_frame(&mut peer)?, (b'x', vec![]));
    Ok(())
}

#[test]
fn reconnect_requires_confirmation_before_output() -> Result<()> {
    let (mut link, mut first) = Attached::open()?;
    frame::write_frame(&mut first, b'r', &[])?;
    assert!(link.next(&mut first)?);
    assert!(!link.interrupt(first)?);
    let mut next = super::accept(&link.listener)?;
    assert!(acknowledge_process(&mut next)?.is_some());
    frame::write_frame(&mut next, b'o', b"unconfirmed")?;
    assert!(
        matches!(super::receive(&link.events)?, Event::Pane(_, PaneEvent::Closed(error)) if error.to_string().contains("Missing terminal attachment boundary"))
    );
    Ok(())
}

fn disconnect(snapshot: &Snapshot, frames: &str, request: &str) -> Result<()> {
    let (mut link, mut first) = Attached::open()?;

    for action in frames.bytes() {
        for _ in 0..snapshot.send(&mut first, action)? {
            if link.next(&mut first)? {
                link.input
                    .try_send(Input::Bytes(b"initial".to_vec()))
                    .unwrap();
                assert_eq!(frame::read_frame(&mut first)?, (b'i', b"initial".to_vec()));
            }
        }
    }

    link.input.begin_replay();
    link.input
        .try_send(Input::UserBytes(b"paste".to_vec()))
        .unwrap();
    link.input.try_send(Input::Bytes(b"\r".to_vec())).unwrap();
    assert!(!link.interrupt(first)?);

    let mut next = super::accept(&link.listener)?;
    let actual = acknowledge_process(&mut next)?;
    if request == "watch" {
        assert_eq!(actual, None);
        frame::write_frame(&mut next, terminal::CURSOR, &link.position.encode())?;
        assert!(!link.next(&mut next)?);
        snapshot.send(&mut next, b'k')?;
        snapshot.send(&mut next, b'r')?;
    } else {
        link.position = Position::new(link.position.0.stream().0, request.parse()?);
        assert_eq!(actual, Some(link.position));
        frame::write_frame(&mut next, terminal::RESUMED, &link.position.encode())?;
    }

    let event = super::receive(&link.events)?;
    assert!(matches!(
        link.input.finish_replay(),
        Err(InputError::Connecting)
    ));
    let stale = link.input.try_send(Input::Bytes(b"stale".to_vec()));

    ensure!(link.apply(event, &mut next)?);
    link.input
        .try_send(Input::Bytes(b"fresh".to_vec()))
        .unwrap();
    assert_eq!(frame::read_frame(&mut next)?, (b'i', b"fresh".to_vec()));
    assert!(matches!(stale, Err(InputError::Connecting)));

    link.exit(next)
}

#[test]
fn a_failed_write_wakes_the_reader_and_never_replays_unconfirmed_input() -> Result<()> {
    let mut writer = None;
    let (mut link, mut first) = Attached::open_with(|stream| {
        writer = Some(stream.try_clone()?);
        Ok(())
    })?;
    frame::write_frame(&mut first, b'r', &[])?;
    assert!(link.next(&mut first)?);

    // macOS accepts writes after the peer shuts down its read half. Shut down
    // the client writer directly and leave the reader waiting for output.
    writer.context("client socket")?.shutdown(Shutdown::Write)?;
    link.input
        .try_send(Input::UserBytes(b"old\r".to_vec()))
        .unwrap();
    assert!(matches!(
        super::receive(&link.events)?,
        Event::Pane(_, PaneEvent::Reconnecting)
    ));
    assert!(link.input.interrupt());

    let mut next = super::accept(&link.listener)?;
    assert_eq!(acknowledge_process(&mut next)?, Some(link.position));
    frame::write_frame(&mut next, terminal::RESUMED, &link.position.encode())?;
    assert!(link.next(&mut next)?);

    link.input.try_send(Input::Bytes(b"new".to_vec())).unwrap();
    assert_eq!(frame::read_frame(&mut next)?, (b'i', b"new".to_vec()));

    drop(link.input);
    assert_eq!(frame::read_frame(&mut next)?, (b'x', vec![]));

    Ok(())
}

#[test]
fn full_queue_preserves_snapshot_and_latest_size() -> Result<()> {
    let (mut link, mut peer) = Attached::open()?;
    let data = vec![b'x'; FRAME_LIMIT];
    let frames = 256;
    let snapshot = Snapshot::try_new()?;
    snapshot.send(&mut peer, b'k')?;
    snapshot.record(&mut peer, 0)?;
    assert!(link.next(&mut peer)?);
    link.input
        .try_send(Input::Bytes(data.repeat(frames)))
        .unwrap();
    assert_eq!(frame::read_frame(&mut peer)?, (b'i', data.clone()));

    for i in 0..session::INPUT_CAPACITY {
        link.input
            .try_send(Input::Bytes(i.to_be_bytes().to_vec()))
            .unwrap();
    }
    assert!(matches!(
        link.input.try_send(Input::Focus),
        Err(InputError::Full)
    ));

    for index in 1..snapshot.records.len() {
        snapshot.record(&mut peer, index)?;
        assert!(!link.next(&mut peer)?);
    }

    for columns in 80..=180 {
        let grid = GridSize { columns, rows: 40 };
        link.input
            .try_send(Input::Fit(grid.try_into().unwrap()))
            .unwrap();
    }

    for _ in 1..frames {
        let (op, frame) = frame::read_frame(&mut peer)?;
        assert_eq!(op, b'i');
        assert!(frame == data);
    }

    let mut ack = 0;
    let mut size = None;
    let mut typed = Vec::new();

    for _ in 0..session::INPUT_CAPACITY + 2 {
        let (op, frame) = frame::read_frame(&mut peer)?;
        match op {
            b'g' if frame.is_empty() => ack += 1,
            terminal::FIT => size = Some(frame),
            b'i' => typed.push(usize::from_be_bytes(frame.try_into().unwrap())),
            _ => panic!("unexpected input {op}"),
        }
    }

    assert_eq!(ack, 1);
    assert_eq!(size, Some(vec![0, 40, 0, 180, 0, 9, 0, 19]));
    assert_eq!(typed, (0..session::INPUT_CAPACITY).collect::<Vec<_>>());

    link.exit(peer)
}

#[test]
fn lean_write_traces() -> Result<()> {
    fn send(input: &mut InputSender, kind: u8) {
        match kind {
            b't' => input.try_send(Input::Bytes(vec![kind])).unwrap(),
            b'u' => input.try_send(Input::UserBytes(vec![kind])).unwrap(),
            b'r' => {
                input.begin_replay();
                input.try_send(Input::UserBytes(vec![kind])).unwrap();
                input.try_send(Input::Bytes(vec![13])).unwrap();
                input.finish_replay().unwrap();
            }
            _ => panic!("unknown batch"),
        }
    }

    for line in include_str!("../../../tests/fixtures/writes.tsv").lines() {
        let fields: [&str; 3] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let [complete, pending, interrupted] = fields;
        let (mut link, mut peer) = Attached::open()?;

        frame::write_frame(&mut peer, b'r', &[])?;
        assert!(link.next(&mut peer)?);
        for kind in complete.bytes() {
            send(&mut link.input, kind);
            if kind != b't' {
                assert_eq!(frame::read_frame(&mut peer)?.0, b'f');
            }
            assert_eq!(frame::read_frame(&mut peer)?, (b'i', vec![kind]));
            if kind == b'r' {
                assert_eq!(frame::read_frame(&mut peer)?, (b'i', vec![13]));
            }
        }

        let data = vec![b'x'; FRAME_LIMIT];
        link.input.try_send(Input::Bytes(data.repeat(256))).unwrap();
        assert_eq!(frame::read_frame(&mut peer)?, (b'i', data));

        for kind in pending.bytes() {
            send(&mut link.input, kind);
        }

        assert_eq!(
            link.interrupt(peer)?,
            interrupted.parse::<bool>()?,
            "{line}"
        );
        assert!(!link.input.interrupt(), "{line}");
    }

    Ok(())
}

#[test]
fn lean_history_traces() -> Result<()> {
    use kade_protocol::terminal::SnapshotMarker;

    let snapshot = Snapshot::try_new()?;
    let expected = (0..1500)
        .map(|n| format!("history {n}"))
        .collect::<Vec<_>>();

    for trace in include_str!("../../../tests/fixtures/history.tsv").lines() {
        let mut fields = trace.split('\t');
        let actions = fields.next().unwrap();
        let selected = fields.next().unwrap().parse::<bool>()?;
        let copy = fields.next().unwrap().parse::<bool>()?;
        let included = fields.next().unwrap().parse::<usize>()?;

        let mut client = Emulator::try_new()?;
        let mut records = snapshot
            .records
            .iter()
            .enumerate()
            .map(|(index, &(end, op))| {
                let start = if index == 0 {
                    0
                } else {
                    snapshot.records[index - 1].0
                };
                let marker = match op {
                    b'r' => SnapshotMarker::Screen,
                    b'p' => SnapshotMarker::History,
                    b'd' => SnapshotMarker::End,
                    _ => unreachable!(),
                };
                let bytes = snapshot.bytes[start..end].to_vec();
                terminal::Event::Snapshot(marker, bytes)
            });

        client.apply(records.next().unwrap())?;
        let end = records.next_back();

        for action in actions.bytes() {
            match action {
                b's' => client.select_all()?,
                b'c' => {
                    client.defer_copy();
                }
                b'b' => client.cancel_deferred_copy(),
                b'o' => {
                    client.feed(b"live row\r\n");
                }
                b'x' => {
                    client.clear_selection()?;
                }
                b'p' => {
                    if let Some(record) = records.next() {
                        client.apply(record)?;
                    }
                }
                _ => panic!("unknown action {trace}"),
            }

            assert!(
                client.copy_selection()?.is_none(),
                "partial copy after {trace}"
            );
        }

        client.apply(terminal::Event::Output(b"after selection\r\n".to_vec()))?;
        for record in records {
            client.apply(record)?;
        }

        assert_eq!(client.copy_pending(), copy, "{trace}");
        let Update::HistoryComplete { copy: requested } = client.apply(end.unwrap())? else {
            panic!("no end record for {trace}");
        };

        assert_eq!(requested, copy, "{trace}");
        assert!(!client.copy_pending(), "{trace}");

        let text = client.copy_selection()?;
        assert_eq!(text.is_some(), selected, "{trace}");
        if let Some(text) = text {
            assert!(
                text.lines().eq(expected
                    .iter()
                    .map(String::as_str)
                    .chain(iter::repeat_n("live row", included))),
                "wrong selection for {trace}"
            );
        }
    }

    Ok(())
}

#[test]
fn a_viewer_loading_history_does_not_hold_keys_for_another_pane() -> Result<()> {
    use kade_client::host::order::Order;
    use std::sync::Arc;

    let order = Arc::new(Order::default());
    let snapshot = Snapshot::try_new()?;
    let (mut left, mut first) = Attached::open()?;
    let (mut right, mut second) = Attached::open()?;
    for (view, host) in [(&mut left, &mut first), (&mut right, &mut second)] {
        view.input.order_with(Arc::clone(&order));
        snapshot.send(host, b'k')?;
        snapshot.record(host, 0)?;
        assert!(view.next(host)?);
    }

    left.input.try_send(Input::Focus).unwrap();
    left.input.try_send(Input::FocusReport(false)).unwrap();
    assert_eq!(frame::read_frame(&mut first)?, (b'f', vec![]));
    assert_eq!(frame::read_frame(&mut first)?, (b'H', vec![0]));
    right.input.try_send(Input::Bytes(vec![1])).unwrap();
    assert_eq!(frame::read_frame(&mut second)?, (b'i', vec![1]));
    left.exit(first)?;
    right.exit(second)
}

#[test]
fn layout_waits_for_input_admission_and_later_keys_wait_for_layout() -> Result<()> {
    use kade_client::host::order::Order;
    use std::sync::Arc;

    let (mut link, mut peer) = Attached::open()?;
    let order = Arc::new(Order::default());
    link.input.order_with(Arc::clone(&order));
    let snapshot = Snapshot::try_new()?;
    snapshot.send(&mut peer, b'k')?;
    snapshot.record(&mut peer, 0)?;
    assert!(link.next(&mut peer)?);
    link.input.try_send(Input::Focus).unwrap();
    link.input.try_send(Input::Bytes(vec![1])).unwrap();
    let Ok(split) = order.command() else {
        panic!("no space for fence")
    };
    link.input.try_send(Input::Bytes(vec![2])).unwrap();
    assert_eq!(frame::read_frame(&mut peer)?, (b'f', vec![]));
    assert_eq!(frame::read_frame(&mut peer)?, (b'i', vec![1]));
    assert_eq!(
        frame::read_frame(&mut peer)?,
        (terminal::INPUT_FENCE, vec![])
    );
    frame::write_frame(&mut peer, terminal::INPUT_FENCE, &[])?;
    split.wait();
    peer.set_nonblocking(true)?;
    frame::read_frame(&mut peer).unwrap_err();
    peer.set_nonblocking(false)?;
    drop(split);
    assert_eq!(frame::read_frame(&mut peer)?, (b'i', vec![2]));
    link.exit(peer)
}
