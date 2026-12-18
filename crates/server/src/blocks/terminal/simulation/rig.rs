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
