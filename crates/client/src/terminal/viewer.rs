//! Drive a terminal attachment and its input queue without a window.

mod input;
mod plan;
use crate::PaneId;
pub use input::{ApplyError, INPUT_CAPACITY, InputSender, KEY_EVENT_CAPACITY};
pub(crate) use plan::Watch;
pub use plan::{Message, ViewerPlan};

use crate::block::Priority;
use crate::host::recovery::RetryDelay;
use crate::host::{Host, Registration};
use crate::session::structure::StructureRequest;
use crate::terminal::{Attachment, Opening, Replica, TerminalStream};
use crate::{Error, Result};
use kade_protocol::terminal::Address;
use kade_protocol::{ProcessRef, frame, terminal};
use std::io::{Error as IoError, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};

/// A change for one live viewer.
pub enum Event {
    /// No stream was created. An admitted request can still have a committed placement.
    LaunchFailed(Option<StructureRequest>),
    /// Retire pending input before replacing the stream.
    Reconnecting,
    /// Reconnection stopped. A later attempt must use the same process.
    Disconnected(Option<ProcessRef>),
    /// Apply the event before acknowledging the screen.
    Terminal {
        /// The connection that supplied this event.
        generation: u64,
        /// An update from the terminal decoder.
        event: terminal::Event,
    },
    /// The host rejected the viewer or sent an invalid stream.
    Closed(Error),
    /// The process exited.
    Exited,
}

struct Writer {
    stream: Box<dyn Write + Send>,
    generation: u64,
}

fn detach(stream: &mut dyn Write) {
    drop(frame::write_frame(stream, b'x', &[]));
}

#[derive(Default)]
struct Pending {
    writer: Option<Writer>,
    viewport: input::Viewport,
}

struct Pane {
    id: PaneId,

    process: OnceLock<ProcessRef>,
    pending: Mutex<Pending>,
    fence: Mutex<Option<mpsc::Sender<()>>>,
    generation: AtomicU64,
    alive: AtomicBool,
    retry: RetryDelay,
}

/// Queued replies cannot keep a retired viewer alive or target a later viewer of the same pane.
#[derive(Clone)]
pub struct Viewer(Weak<Pane>);

impl Viewer {
    /// The local pane identity, while the matching input sender is still live.
    #[must_use]
    pub fn active_pane(&self) -> Option<PaneId> {
        let pane = self.0.upgrade()?;
        pane.active().then_some(pane.id)
    }

    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }

    pub(crate) fn retire(&self) {
        if let Some(pane) = self.0.upgrade() {
            pane.retire();
            pane.generation.store(0, Ordering::Release);
        }
    }

    fn bind_launch(&self, process: ProcessRef) {
        if let Some(pane) = self.0.upgrade() {
            pane.process.get_or_init(|| process);
        }
    }

    pub(crate) fn process(&self) -> Option<ProcessRef> {
        self.0.upgrade()?.process.get().copied()
    }
}

impl Pane {
    fn new(id: PaneId) -> Self {
        Self {
            id,
            process: OnceLock::new(),
            pending: Mutex::default(),
            fence: Mutex::default(),
            generation: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            retry: RetryDelay::default(),
        }
    }

    fn active(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn retire(&self) {
        self.alive.store(false, Ordering::Release);
        self.retry.cancel();
    }

    fn clear_writer(&self) {
        self.generation.store(0, Ordering::Release);
        self.fence.lock().expect("input fence").take();
        self.pending.lock().expect("terminal input").writer = None;
    }
}

/// The receiving half of a viewer. Use a background thread for blocking reads.
pub struct Driver {
    pane: Arc<Pane>,
    inputs: input::Inbox,
}

/// Create a viewer before opening its stream so that it can queue initial input.
#[must_use]
pub fn channel(id: PaneId) -> (InputSender, Driver) {
    open(Pane::new(id))
}

/// Create a bound, in-memory viewer for tests without starting a shell.
#[cfg(feature = "simulation")]
#[must_use]
fn simulated(id: PaneId, process: ProcessRef) -> (InputSender, Driver) {
    open(Pane {
        process: OnceLock::from(process),
        ..Pane::new(id)
    })
}

fn open(pane: Pane) -> (InputSender, Driver) {
    let pane = Arc::new(pane);
    let (input, inputs) = InputSender::new(Arc::clone(&pane));
    (input, Driver { pane, inputs })
}

impl Driver {
    /// Open a terminal and follow its process through reconnects.
    /// Return false from the callback when its receiver closes.
    pub fn connect(
        self,
        host: &Host,
        name: &str,
        address: Address,
        priority: Priority,
        emit: impl Fn(Event) -> bool,
    ) {
        let active = || self.pane.active();
        let Some(opened) = host.recovery().attach(priority, active, || {
            host.open_attachment(&Opening::watch(address, name)?)
                .map(Registration::Started)
        }) else {
            return;
        };
        let bound = match address {
            Address::Bound(process) => Some(process),
            Address::Lookup => None,
        };
        self.run(host, name, bound, opened, emit);
    }

    /// Continue an admitted launch without opening a second stream.
    /// Return false from the callback to retire this viewer.
    pub fn registered(
        self,
        host: &Host,
        name: &str,
        registration: Registration,
        emit: impl Fn(Event) -> bool,
    ) {
        self.run(host, name, None, Ok(registration), emit);
    }

    fn run(
        self,
        host: &Host,
        name: &str,
        expected: Option<ProcessRef>,
        opened: Result<Registration>,
        emit: impl Fn(Event) -> bool,
    ) {
        let Self { pane, inputs } = self;
        let reader = Reader {
            pane,
            host,
            name,
            emit,
        };
        let mut address = expected;
        let refused_bound = expected.is_some() && opened.is_err();
        let result = opened.and_then(|initial| {
            let attachment = match initial {
                Registration::Started(attachment) => attachment,
                Registration::Recovered(attachment) => {
                    reader.discard_early_input()?;
                    attachment
                }
            };
            address = Some(attachment.pending.process);
            reader.run(attachment, &inputs)
        });
        reader.pane.clear_writer();
        drop(inputs);
        let event = match result {
            Ok(()) => Event::Exited,
            Err(error) if refused_bound || error.disconnected() => {
                tracing::debug!(%refused_bound, "Terminal detached");
                Event::Disconnected(address)
            }
            Err(error) => Event::Closed(error),
        };
        let _closed = reader.send(event);
    }
}

struct Reader<'a, F> {
    pane: Arc<Pane>,
    host: &'a Host,
    name: &'a str,
    emit: F,
}

impl<F: Fn(Event) -> bool> Reader<'_, F> {
    fn discard_early_input(&self) -> Result<()> {
        self.pane.generation.fetch_add(1, Ordering::Release);
        self.send(Event::Reconnecting)
    }

    fn send(&self, event: Event) -> Result<()> {
        if self.pane.active() && (self.emit)(event) {
            return Ok(());
        }
        self.pane.retire();
        Err(Error::Canceled("Terminal view"))
    }

    fn run(&self, mut attachment: Attachment, inputs: &input::Inbox) -> Result<()> {
        let mut decoder = Replica::new(self.name);
        let mut inputs = Some(inputs);
        let mut current = self.pane.generation.load(Ordering::Acquire);

        loop {
            if !self.pane.active() {
                detach(&mut *attachment.link.write);
                return Ok(());
            }

            let process = attachment.pending.process;
            let (opening, mut stream) = decoder.attach(attachment.pending)?;
            self.pane.process.get_or_init(|| process);

            self.pane.pending.lock().expect("terminal input").writer = Some(Writer {
                stream: attachment.link.write,
                generation: current,
            });
            self.pane.generation.store(current, Ordering::Release);

            self.send(Event::Terminal {
                generation: current,
                event: opening,
            })?;

            if let Some(rx) = inputs.take() {
                rx.start(Arc::clone(&self.pane));
            }

            let error = loop {
                let (op, data) = match TerminalStream::read(&mut *attachment.link.read) {
                    Ok(frame) => frame,
                    Err(error) => break error,
                };

                if op == terminal::INPUT_FENCE && data.is_empty() {
                    let reply = self.pane.fence.lock().expect("input fence").take();
                    if let Some(reply) = reply {
                        let _closed = reply.send(());
                    }
                    continue;
                }
                let Some(event) = stream.receive(op, data)? else {
                    continue;
                };
                if matches!(event, terminal::Event::Exited) {
                    return Ok(());
                }

                self.send(Event::Terminal {
                    generation: current,
                    event,
                })?;
            };

            self.pane.clear_writer();
            decoder = stream.detach();
            let Some(next) = self.reconnect(&decoder, error)? else {
                return Ok(());
            };

            attachment = next;
            current = current.checked_add(1).ok_or(Error::GenerationLimit)?;
        }
    }

    fn reconnect(&self, decoder: &Replica<'_>, error: IoError) -> Result<Option<Attachment>> {
        if !self.pane.active() {
            return Ok(None);
        }
        let Some(request) = decoder.reconnect_request()? else {
            return Err(error.into());
        };

        self.send(Event::Reconnecting)?;

        let alive = || self.pane.active();
        let attachment = self.host.resume(&request, &self.pane.retry, alive);
        if !alive() || attachment.is_some() {
            return Ok(attachment);
        }
        Err(error.into())
    }
}

#[cfg(test)]
mod tests;
