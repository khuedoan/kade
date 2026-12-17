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
