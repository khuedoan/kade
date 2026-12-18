mod attachment;
mod block;
mod command;
mod completion;
mod control;
mod error;
mod graphics;
mod grid;
mod inbox;
mod metadata;
mod process;
pub(crate) use process::PendingProcess;
mod pty;
mod reader;
mod resume;
mod scrollback;
#[cfg(test)]
mod simulation;
mod sizing;
mod status;
mod stream;
mod viewers;
mod writer;

use crate::program_status::Report;
pub(crate) use attachment::ViewStart;
use block::{Initial, TerminalBlock};
use completion::Exit;
pub(crate) use completion::{ExitStatus, Finished, Job};
pub(crate) use error::{Error, Result};
use inbox::{Inbox, Requests};
use kade_protocol::api::activity::TerminalProgress;
pub(crate) use kade_protocol::api::block::CaptureRange;
use kade_protocol::frame::FRAME_LIMIT;
use kade_protocol::terminal::{
    FocusMode, GridSize, OUTPUT_WINDOW as OUTPUT_QUEUE, PaneControlStatus, PaneController,
    Position, TerminalNotice,
};

use kade_session::Lifecycle;
use kade_session::ownership::Ownership;
use kade_session::terminal::{Grid, TerminalEvent};
use portable_pty::MasterPty;
use std::convert::Infallible;
use std::ops::ControlFlow;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use writer::{PtyInput, Writer};

pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);

const ATTACHMENT_LIMIT: usize = 32;
const INPUT_QUEUE: usize = 64;
const ATTACHMENT_STALL_LIMIT: Duration = Duration::from_secs(5);

enum Output {
    Display(Arc<[u8]>),
    Reply(Vec<u8>),
    Report(Report),
    Restart(Vec<u8>),
}

pub(crate) trait ProgramControls: Send + 'static {
    fn restart(&mut self, _bytes: &[u8], _pid: u32) {}

    fn tick(&mut self, _pid: u32) {}

    fn exit(&mut self) {}
}

#[cfg(test)]
pub(crate) struct Plain;

#[cfg(test)]
impl ProgramControls for Plain {}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
struct Frame(u8, Arc<[u8]>);

impl From<TerminalEvent> for Frame {
    fn from(change: TerminalEvent) -> Self {
        match change {
            TerminalEvent::Output(bytes) => Self(b'o', bytes),
            TerminalEvent::Released => Self::new(b'o', []),
            TerminalEvent::Resized(grid) => Self::new(b's', GridSize::encode(grid)),
        }
    }
}

impl Frame {
    fn new(kind: u8, data: impl Into<Arc<[u8]>>) -> Self {
        Self(kind, data.into())
    }
}

#[derive(Clone, Default)]
struct Delivery(Arc<Progress>);

#[derive(Default)]
struct Progress {
    lagged: AtomicBool,
    delivered: AtomicU64,
}

impl Delivery {
    fn lagged(&self) -> bool {
        self.0.lagged.load(Ordering::Acquire)
    }
    fn issued(&self) -> u64 {
        self.0.delivered.load(Ordering::Acquire)
    }

    fn admit(&self, frame: Frame) -> Option<Frame> {
        if self.lagged() {
            return None;
        }
        if matches!(frame.0, b'o' | b's') {
            self.0.delivered.fetch_add(1, Ordering::Release);
        }
        Some(frame)
    }
}

struct Viewer {
    start: Position,
    applied: Option<u64>,
    delivery: Delivery,
    id: u64,
    plain: bool,
    focus: FocusMode,
    size: Option<Grid>,
    sizing: sizing::Policy,
    can_resize: bool,

    control: Option<control::Binding>,
    control_watch: Option<ControlWatch>,
    input_rejected: bool,
    paste: viewers::PasteSlot,

    output: flume::Sender<Frame>,
    drained: Receiver<Infallible>,
}

impl Viewer {
    fn publish(&self, frame: Frame) -> bool {
        if self.output.try_send(frame).is_ok() {
            return true;
        }
        self.delivery.0.lagged.store(true, Ordering::Release);
        false
    }
}

enum ControlWatch {
    Pending,
    Reported(PaneControlStatus),
}

struct ViewerInput {
    id: u64,
    kind: u8,
    bytes: Vec<u8>,
    accepted: SyncSender<()>,
}

pub(crate) fn respond<T>(reply: &SyncSender<T>, value: T) {
    drop(reply.send(value));
}

struct Registration {
    start: ViewStart,
    output: flume::Sender<Frame>,
    drained: Receiver<Infallible>,
    reply: SyncSender<Result<Initial>>,
}

enum Request {
    Attach(Registration),
    Input(u64, u8, Vec<u8>),
    InputBytes(ViewerInput),
    Wake,
    Detach(u64),
    SetHidden(bool, SyncSender<()>),
    Command(command::Command),
    Output(Output),
    Scrollback(SyncSender<Option<String>>),
    ControlStatus(SyncSender<PaneControlStatus>),
    ChildExited(Exit),
    OutputClosed,
}

#[derive(Clone, Copy)]
pub(crate) enum ProcessEvent<'event> {
    Focused(u64),
    OwnerChanged(Option<PaneController>),
    Resized(GridSize),
    Started,
    Status,
    Bell,
    Notice(&'event TerminalNotice),
    Title(&'event str),
    Pwd(&'event str),
    Progress(Option<TerminalProgress>),
    Exited(u32),
}

pub(crate) const RETAINED_JOBS: usize = 32;

pub(crate) struct TerminalProcess {
    requests: Requests,
    attachments: AtomicUsize,

    stopping: AtomicBool,
    reader_wake: UnixStream,
    output_ended: Arc<AtomicBool>,
    child: Mutex<Option<process::Child>>,

    finished: OnceLock<Arc<Finished>>,
    exit: Arc<ExitStatus>,
    metadata: Mutex<metadata::Metadata>,

    job: Option<Job>,
    wide: AtomicBool,
    pub pid: u32,
}

impl TerminalProcess {
    /// Wait until the worker has released its viewers. A stopped worker has none.
    pub(crate) fn set_hidden(&self, hidden: bool) {
        let _stopped = self
            .requests
            .call(|reply| Request::SetHidden(hidden, reply));
    }
}

fn serve(
    mut pane: Pane,
    mut incoming: Inbox,
    mut controls: impl ProgramControls,
    shell: &TerminalProcess,
    report: impl Fn(ProcessEvent<'_>),
) {
    let mut tick = Instant::now();
    let report = |event: ProcessEvent<'_>| {
        if shell.observe(event) {
            report(ProcessEvent::Status);
        } else if matches!(event, ProcessEvent::Progress(_)) {
            return;
        }
        report(event);
    };

    loop {
        if pane.lifecycle.held() && shell.stopping.load(Ordering::Relaxed) {
            break;
        }

        if !pane.lifecycle.held() && tick.elapsed() >= Duration::from_secs(1) {
            controls.tick(shell.pid);
            tick = Instant::now();
        }

        let timeout = pane.block.output_timeout(pane.poll_timeout());
        let request = incoming.next(pane.can_read_output(Instant::now()), timeout);
        if pane.step(request, shell, &mut controls, &report).is_break() {
            break;
        }
    }

    drop(incoming);
    attachment::drain(pane.block.viewers, Duration::from_secs(1));
}

struct Pane {
    lifecycle: Lifecycle<Box<dyn MasterPty + Send>, Exit>,
    writer: Writer,
    block: TerminalBlock,
    sizing: Ownership,
    control: control::Control,

    display_wait: Option<(u64, Instant)>,
    pending_input: Option<ViewerInput>,
    focus_reports: Option<(u64, Arc<()>)>,
}

impl Pane {
    fn new(
        master: Box<dyn MasterPty + Send>,
        input: SyncSender<PtyInput>,
        grid: Grid,
        generation: [u8; 16],
        term: Option<&str>,
    ) -> Self {
        Self {
            lifecycle: Lifecycle::new(master),
            writer: Writer::new(input),
            block: TerminalBlock::new(grid, generation, term),
            sizing: Ownership::empty(),
            control: control::Control::default(),

            display_wait: None,
            pending_input: None,
            focus_reports: None,
        }
    }

    fn can_read_output(&mut self, now: Instant) -> bool {
        if !self.lifecycle.reading() {
            return false;
        }

        let controller = self.control.current(&self.block.viewers);
        let Some(viewer) = controller else {
            self.display_wait = None;
            return true;
        };

        if viewer.output.len() >= OUTPUT_QUEUE / 2 {
            return false;
        }

        if let Some(applied) = viewer.applied
            && let Some(published) = self.block.published(viewer)
            && published.saturating_sub(applied) >= (OUTPUT_QUEUE / 2) as u64
        {
            if let Some((id, since)) = self.display_wait
                && id == viewer.id
            {
                return now.duration_since(since) >= ATTACHMENT_STALL_LIMIT;
            }
            self.display_wait = Some((viewer.id, now));
            return false;
        }
        self.display_wait = None;
        true
    }

    fn step(
        &mut self,
        request: Request,
        shell: &TerminalProcess,
        controls: &mut impl ProgramControls,
        report: &impl Fn(ProcessEvent<'_>),
    ) -> ControlFlow<()> {
        let owner = self.control.controller(&self.block.viewers);
        let before = owner.map(PaneController::attachment);
        let size = self.block.grid;
        let mut input = None;

        self.refresh_input_mode(&request);

        match request {
            Request::Attach(registration) => self.block.register(registration),
            Request::SetHidden(hidden, reply) => {
                self.block.hidden = hidden;
                if hidden {
                    self.block.viewers.clear();
                }
                respond(&reply, ());
            }
            Request::Detach(id) => self.block.viewers.retain(|viewer| viewer.id != id),
            Request::Command(command) => self.command(command)?,
            Request::ControlStatus(reply) => {
                respond(&reply, self.control.summary(&self.block.viewers));
            }
            Request::Input(id, op, data) => {
                self.viewer_message(id, op, &data, before == Some(id), report);
            }
            Request::InputBytes(data) => {
                input = self.viewer_input(data, before)?;
            }
            Request::Wake => {}
            Request::Output(_) | Request::OutputClosed if !self.lifecycle.reading() => {
                return ControlFlow::Continue(());
            }
            Request::Output(Output::Display(bytes)) => self.display(bytes, report),
            Request::Output(Output::Reply(bytes)) => {
                if self.lifecycle.accepts_changes() {
                    self.writer.reply(bytes);
                }
            }
            Request::Output(Output::Report(event)) => {
                if matches!(event, Report::Prompt | Report::Reset) {
                    report(ProcessEvent::Progress(None));
                }
                if let Some(bytes) = self.block.status.update(event) {
                    shell.update_program(&bytes, report);
                    self.block.broadcast_status(bytes);
                }
            }
            Request::Output(Output::Restart(bytes)) => controls.restart(&bytes, shell.pid),
            Request::Scrollback(reply) => {
                respond(&reply, scrollback::capture(self.block.engine()));
            }
            Request::ChildExited(_) if self.lifecycle.pty().is_none() => {
                return ControlFlow::Continue(());
            }
            Request::ChildExited(exit) => {
                if exit.writers_remain {
                    shell.exit.report(exit.code, report);
                }
                self.lifecycle.exited(exit);
            }
            Request::OutputClosed => {
                self.block.release_output();
                shell.output_ended.store(true, Ordering::Release);
                self.lifecycle.output_closed();
            }
        }

        self.block.release_due(Instant::now());
        self.complete_if_drained(shell, controls, report)?;
        self.sync_viewers(shell, input);

        if self.block.grid != size {
            report(ProcessEvent::Resized(self.block.grid.into()));
        }

        let next = self.control.controller(&self.block.viewers);
        if owner != next {
            report(ProcessEvent::OwnerChanged(next));
        }

        ControlFlow::Continue(())
    }

    fn host_replies(&self) -> bool {
        self.control
            .current(&self.block.viewers)
            .is_none_or(|viewer| !viewer.plain)
    }

    fn display(&mut self, display: Arc<[u8]>, report: &impl Fn(ProcessEvent<'_>)) {
        let replies =
            (self.lifecycle.accepts_changes() && self.host_replies()).then_some(&mut self.writer);
        self.block.display(display, replies, report, Instant::now());
    }
}
