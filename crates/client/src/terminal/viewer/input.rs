mod render;
use super::{Pane, Writer};
use crate::host::order::{Order, Turn};
use crate::terminal::{Generation, InputError, QueuedInput};
use async_channel::{Receiver, Sender, TrySendError};
use kade_protocol::terminal::{Claim, Geometry, INPUT_FENCE, Input, Intent};
use kade_protocol::{ProcessRef, frame};
pub use render::ApplyError;
use render::TerminalView;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use std::{io, mem, thread};

/// Maximum number of queued messages before only key events are admitted.
pub const INPUT_CAPACITY: usize = 256;

/// A keystroke can produce both a press and a release.
pub const KEY_EVENT_CAPACITY: usize = INPUT_CAPACITY * 2;

#[derive(Clone, Copy)]
enum Change {
    Applied,
    Progress(u64),
    Request([u8; 16]),
    Resize(Geometry),
}

#[derive(Default)]
pub(super) struct Viewport {
    generation: u64,
    size: Option<Geometry>,
    applied: bool,
    progress: Option<u64>,
    request: Option<[u8; 16]>,
}

impl Viewport {
    fn update(&mut self, generation: u64, change: Change) -> bool {
        let wake = self.generation != generation;
        if wake {
            *self = Self {
                generation,
                ..Self::default()
            };
        }

        match change {
            Change::Applied => self.applied = true,
            Change::Progress(count) => self.progress = Some(count),
            Change::Request(key) => self.request = Some(key),
            Change::Resize(size) => self.size = Some(size),
        }

        wake
    }

    fn deliver(self, generation: u64) -> impl Iterator<Item = Input> {
        let active = Generation::connected(self.generation).is_some_and(|g| g.current(generation));

        self.size
            .filter(|_| active)
            .map(Input::Fit)
            .into_iter()
            .chain(self.progress.filter(|_| active).map(Input::Progress))
            .chain((active && self.applied).then_some(Input::SnapshotApplied))
            .chain(
                self.request
                    .filter(|_| active)
                    .map(|key| Input::ClaimControl(Claim::Request, key)),
            )
    }
}

pub(super) struct Inbox {
    ready: Receiver<()>,
    messages: Receiver<Message>,
}

impl Inbox {
    pub(super) fn start(&self, pane: Arc<Pane>) {
        let ready = self.ready.clone();
        let messages = self.messages.clone();
        thread::spawn(move || pane.write_input(&ready, &messages));
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.messages.close();
        while self.messages.try_recv().is_ok() {}
        self.ready.close();
    }
}

pub(super) enum Message {
    Input(QueuedInput<Submission>),
    Fence(QueuedInput<Arc<Turn>>),
    Refresh,
}

pub(super) struct Submission {
    batch: InputBatch,
    turn: Option<Arc<Turn>>,
    written: Option<Arc<AtomicUsize>>,
}

enum InputBatch {
    Single(Input),
    Replay(Vec<Input>),
}

impl InputBatch {
    fn contains_command_input(&self) -> bool {
        let command = |input: &Input| {
            input.requests_focus()
                && !matches!(input, Input::Intent(view) if matches!(view.intent, Intent::Mouse { .. }))
        };
        match self {
            Self::Single(input) => command(input),
            Self::Replay(batch) => batch.iter().any(command),
        }
    }

    fn inputs(self) -> impl Iterator<Item = Input> {
        let (item, batch) = match self {
            Self::Single(input) => (Some(input), Vec::new()),
            Self::Replay(batch) => (None, batch),
        };
        item.into_iter().chain(batch)
    }
}

#[derive(PartialEq, Eq)]
enum Screen {
    Opening,
    Ready(u64),
    Interrupted,
}

impl Screen {
    const fn generation(&self) -> u64 {
        match self {
            Self::Opening => 1,
            Self::Ready(generation) => *generation,
            Self::Interrupted => 0,
        }
    }
}

/// Input for one viewer. Dropping it retires the viewer and its queued events.
pub struct InputSender {
    queue: Sender<Message>,
    order: Option<Arc<Order>>,
    stream: Arc<()>,
    first_screen: Option<Sender<()>>,
    view: TerminalView,
    screen: Screen,
    requested: Option<[u8; 16]>,

    submitted: usize,
    written: Arc<AtomicUsize>,
    buffered: Option<(u64, Vec<Input>)>,

    pane: Arc<Pane>,
}

impl Drop for InputSender {
    fn drop(&mut self) {
        self.pane.retire();
    }
}

impl InputSender {
    pub(super) fn new(pane: Arc<Pane>) -> (Self, Inbox) {
        let (queue, messages) = async_channel::bounded(KEY_EVENT_CAPACITY);
        let (first_screen, ready) = async_channel::bounded(1);
        let tx = Self {
            queue,
            order: None,
            stream: Arc::default(),
            first_screen: Some(first_screen),
            view: TerminalView::default(),
            screen: Screen::Opening,
            requested: None,

            submitted: 0,
            written: Arc::default(),
            buffered: None,

            pane,
        };

        (tx, Inbox { ready, messages })
    }

    /// Tag events with this viewer so a replacement can reject them.
    #[must_use]
    pub fn viewer(&self) -> super::Viewer {
        super::Viewer(Arc::downgrade(&self.pane))
    }

    /// Sequence input with structural edits on the same host.
    pub fn order_with(&mut self, order: Arc<Order>) {
        self.order = Some(order);
    }

    /// Whether input is still buffered or an earlier write is unconfirmed.
    #[must_use]
    pub fn pending_input(&self) -> bool {
        self.submitted != self.written.load(Ordering::Acquire) || self.buffered.is_some()
    }

    /// Process bound by the launch receipt or the first valid screen.
    #[must_use]
    pub fn process(&self) -> Option<ProcessRef> {
        self.pane.process.get().copied()
    }

    /// Freeze the previous stream's count before accepting any new keys.
    /// A late write can only complete against its original counter.
    pub fn interrupt(&mut self) -> bool {
        self.screen = Screen::Interrupted;
        self.stream = Arc::default();
        let written = mem::take(&mut self.written);
        mem::take(&mut self.submitted) != written.load(Ordering::Acquire)
    }

    fn screen_ready(&mut self, generation: u64) -> Result<(), InputError> {
        if !self.current(generation) {
            return Err(InputError::Connecting);
        }

        if self.screen != Screen::Ready(generation)
            && let Some(key) = self.requested
        {
            self.refresh(generation, Change::Request(key))?;
        }

        if let Some(ready) = self.first_screen.take() {
            ready.try_send(()).map_err(|_| InputError::Disconnected)?;
        }
        self.screen = Screen::Ready(generation);
        Ok(())
    }

    fn current(&self, generation: u64) -> bool {
        self.pane.active()
            && Generation::connected(generation)
                .is_some_and(|g| g.current(self.pane.generation.load(Ordering::Acquire)))
    }

    /// Whether this viewer has requested ownership.
    #[must_use]
    pub const fn wants_control(&self) -> bool {
        self.requested.is_some()
    }

    /// Group the following input into one queue entry for this screen.
    pub fn begin_replay(&mut self) {
        self.buffered = Some((self.screen.generation(), Vec::new()));
    }

    /// Submit the complete batch against its original screen.
    ///
    /// # Panics
    /// Panics if the caller did not start a replay.
    ///
    /// # Errors
    /// Reject an inactive connection or a full queue.
    pub fn finish_replay(&mut self) -> Result<(), InputError> {
        let (generation, inputs) = self.buffered.take().expect("active input replay");
        if inputs.is_empty() {
            return Ok(());
        }

        self.enqueue(generation, InputBatch::Replay(inputs))
    }

    /// Queue one input against the displayed screen.
    ///
    /// # Errors
    /// Reject a closed connection, inactive screen or full queue.
    pub fn try_send(&mut self, input: Input) -> Result<(), InputError> {
        let generation = self.screen.generation();
        let input = self.view.prepare(input);

        match input {
            Input::ClaimControl(claim, key) => {
                if matches!(self.screen, Screen::Ready(_)) && self.current(generation) {
                    self.enqueue(generation, InputBatch::Single(input))?;
                } else if claim == Claim::Take {
                    return Err(InputError::Connecting);
                }

                self.requested = (claim != Claim::Release).then_some(key);
                Ok(())
            }
            Input::Progress(count) => self.refresh(generation, Change::Progress(count)),
            Input::SnapshotApplied => self.refresh(generation, Change::Applied),
            Input::Fit(grid) => self.refresh(generation, Change::Resize(grid)),
            input => {
                if let Some((_, buffer)) = &mut self.buffered {
                    buffer.push(input);
                    Ok(())
                } else {
                    self.enqueue(generation, InputBatch::Single(input))
                }
            }
        }
    }

    fn refresh(&self, generation: u64, change: Change) -> Result<(), InputError> {
        if !self.current(generation) {
            return Err(InputError::Connecting);
        }

        let wake = self
            .pane
            .pending
            .lock()
            .expect("terminal input")
            .viewport
            .update(generation, change);

        if wake
            && matches!(
                self.queue.try_send(Message::Refresh),
                Err(TrySendError::Closed(_))
            )
        {
            return Err(InputError::Disconnected);
        }

        Ok(())
    }

    fn enqueue(&mut self, issued: u64, batch: InputBatch) -> Result<(), InputError> {
        let active = self.pane.generation.load(Ordering::Acquire);
        let command = batch.contains_command_input();
        let written = command.then(|| Arc::clone(&self.written));
        if !self.current(issued) {
            return Err(InputError::Connecting);
        }
        if self.queue.len() >= INPUT_CAPACITY
            && !matches!(&batch, InputBatch::Single(input) if input.key_event().is_some())
        {
            return Err(InputError::Full);
        }
        let turn = if let Some(order) = &self.order
            && !matches!(
                batch,
                InputBatch::Single(Input::Focus | Input::FocusReport(_))
            ) {
            let queue = self.queue.downgrade();
            Some(order.input(&self.stream, move |turn| {
                if let Some(queue) = queue.upgrade()
                    && let Some(fence) = QueuedInput::new(issued, active, turn)
                    && matches!(
                        queue.try_send(Message::Fence(fence)),
                        Err(TrySendError::Full(_))
                    )
                {
                    return Err(InputError::Full);
                }
                Ok(())
            })?)
        } else {
            None
        };
        let Some(queued) = QueuedInput::new(
            issued,
            active,
            Submission {
                batch,
                turn,
                written,
            },
        ) else {
            return Err(InputError::Connecting);
        };

        self.queue
            .try_send(Message::Input(queued))
            .map_err(|error| match error {
                TrySendError::Full(_) => InputError::Full,
                TrySendError::Closed(_) => InputError::Disconnected,
            })?;

        self.submitted += usize::from(command);
        Ok(())
    }
}

impl Writer {
    fn fence(&mut self, pane: &Pane, turn: QueuedInput<Arc<Turn>>) -> io::Result<()> {
        let Some(turn) = turn.deliver(self.generation) else {
            return Ok(());
        };
        turn.wait();
        let (send, reply) = mpsc::channel();
        {
            let mut slot = pane.fence.lock().expect("input fence");
            if pane.generation.load(Ordering::Acquire) != self.generation {
                return Err(io::ErrorKind::NotConnected.into());
            }
            *slot = Some(send);
        }
        frame::write_frame(&mut *self.stream, INPUT_FENCE, &[])?;
        reply
            .recv_timeout(Duration::from_secs(10))
            .map_err(|err| match err {
                mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut.into(),
                mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::NotConnected.into(),
            })
    }

    fn send(&mut self, pane: &Pane, input: Input) -> io::Result<()> {
        if pane.active()
            && Generation::connected(self.generation)
                .is_some_and(|g| g.current(pane.generation.load(Ordering::Acquire)))
        {
            input.write(&mut *self.stream)
        } else {
            Err(io::ErrorKind::NotConnected.into())
        }
    }
}

impl Message {
    fn deliver(
        self,
        generation: u64,
        viewport: Viewport,
        mut send: impl FnMut(Input) -> io::Result<()>,
    ) -> io::Result<()> {
        let submission = match self {
            Self::Refresh | Self::Fence(_) => None,
            Self::Input(queued) => queued.deliver(generation),
        };
        let (batch, written, turn) =
            submission.map_or_default(|s| (Some(s.batch), s.written, s.turn));
        if let Some(turn) = &turn {
            turn.wait();
        }
        let keys = batch.into_iter().flat_map(InputBatch::inputs);

        for input in viewport.deliver(generation).chain(keys) {
            send(input)?;
        }

        if let Some(written) = written {
            written.fetch_add(1, Ordering::Release);
        }

        Ok(())
    }
}

impl Pane {
    fn write_input(&self, ready: &Receiver<()>, messages: &Receiver<Message>) {
        let mut current = None;

        let ready = ready.recv_blocking().is_ok();
        while ready && let Ok(message) = messages.recv_blocking() {
            let pending = mem::take(&mut *self.pending.lock().expect("terminal input"));
            current = pending.writer.or(current);
            let Some(writer) = current.as_mut() else {
                continue;
            };

            let generation = writer.generation;
            if self.generation.load(Ordering::Acquire) != generation {
                continue;
            }

            let result = match message {
                Message::Fence(turn) => Message::Refresh
                    .deliver(generation, pending.viewport, |input| {
                        writer.send(self, input)
                    })
                    .and_then(|()| writer.fence(self, turn)),
                message => message.deliver(generation, pending.viewport, |input| {
                    writer.send(self, input)
                }),
            };

            if let Err(error) = result {
                if self
                    .generation
                    .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    tracing::warn!(generation, kind = ?error.kind(), "Terminal input failed");
                }
                // The socket can still be healthy. The reader reconnects once the host closes it.
                super::detach(&mut *writer.stream);
                current = None;
            }
        }

        let pending = self.pending.lock().expect("terminal input").writer.take();
        if let Some(mut writer) = pending.or(current) {
            super::detach(&mut *writer.stream);
        }
    }
}

#[cfg(feature = "simulation")]
impl super::Driver {
    /// Accept pending input through the same delivery path as the writer.
    ///
    /// # Panics
    /// Panics if another thread panicked while updating pending input.
    #[must_use]
    pub fn drain(&self) -> Vec<Input> {
        let mut received = Vec::new();

        while let Ok(message) = self.inputs.messages.try_recv() {
            let viewport =
                mem::take(&mut self.pane.pending.lock().expect("terminal input").viewport);
            let generation = self.pane.generation.load(Ordering::Acquire);
            message
                .deliver(generation, viewport, |input| {
                    received.push(input);
                    Ok(())
                })
                .expect("collecting input in memory cannot fail");
        }

        received
    }
}

#[cfg(test)]
mod tests;
