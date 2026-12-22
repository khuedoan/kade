//! Cut a real Ghostty screen, history or replay at each point in the Lean traces.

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
