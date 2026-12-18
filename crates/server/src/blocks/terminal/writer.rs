//! The PTY writer owns the bounded input channel and the ordered reply backlog.
use super::{FRAME_LIMIT, INPUT_QUEUE, Pane, Requests, ViewerInput, respond};
use kade_protocol::frame;
use kade_session::terminal::flow;
use kade_terminal::Engine;
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Weak};

pub(super) struct Writer {
    input: SyncSender<PtyInput>,
    user: Budget,
    replies: Budget,
    pending: VecDeque<Vec<u8>>,
    ordinary_bytes: usize,
}

pub(super) const USER_BYTES: usize = frame::MAX_MESSAGE_BYTES + kade_terminal::PASTE_OVERHEAD;
const REPLY_BYTES: usize = INPUT_QUEUE * FRAME_LIMIT;

struct Budget(Arc<AtomicUsize>);

impl Budget {
    fn new(limit: usize) -> Self {
        Self(Arc::new(AtomicUsize::new(limit)))
    }

    fn reserve(&self, bytes: usize) -> Option<Permit> {
        let minimum = size_of::<PtyInput>();
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |free| {
                flow::reserve(free, bytes, minimum)
            })
            .ok()?;
        Some(Permit {
            free: Arc::clone(&self.0),
            cost: bytes.max(minimum),
        })
    }
}

struct Permit {
    free: Arc<AtomicUsize>,
    cost: usize,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.free.fetch_add(self.cost, Ordering::Relaxed);
    }
}

pub(super) struct PtyInput {
    _permit: Permit,
    bytes: Vec<u8>,
    focus: Option<Weak<()>>,
}

impl PtyInput {
    #[cfg(test)]
    pub(super) fn into_bytes(self) -> Option<Vec<u8>> {
        if let Some(focus) = self.focus {
            focus.upgrade()?;
        }

        Some(self.bytes)
    }
}

impl ViewerInput {
    pub(super) fn enqueue_encoded(
        self,
        writer: &Writer,
        bytes: Vec<u8>,
        focus: Option<Weak<()>>,
    ) -> Option<Self> {
        if !bytes.is_empty()
            && matches!(
                writer.queue(bytes, focus, &writer.user),
                Err(TrySendError::Full(_))
            )
        {
            return Some(self);
        }
        respond(&self.accepted, ());
        None
    }

    pub(super) fn enqueue(self, writer: &Writer) -> Option<Self> {
        match writer.queue(self.bytes, None, &writer.user) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {
                respond(&self.accepted, ());
                None
            }
            Err(TrySendError::Full(input)) => Some(Self {
                bytes: input,
                ..self
            }),
        }
    }
}

pub(super) fn write_input(
    writer: &mut dyn io::Write,
    input: mpsc::Receiver<PtyInput>,
    requests: &Requests,
) {
    for data in &input {
        if data
            .focus
            .as_ref()
            .is_none_or(|focus| focus.upgrade().is_some())
            && writer
                .write_all(&data.bytes)
                .and_then(|()| writer.flush())
                .is_err()
        {
            break;
        }
        drop(data);
        if !requests.wake() {
            break;
        }
    }

    drop(input);
    requests.wake();
}

// Ghostty emits the same CSI 48 report on mode 2048 enable and on resize.
fn is_size(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1b[48;") && bytes.ends_with(b"t")
}

impl Writer {
    pub(super) fn new(input: SyncSender<PtyInput>) -> Self {
        Self {
            input,
            user: Budget::new(USER_BYTES),
            replies: Budget::new(REPLY_BYTES),
            pending: VecDeque::new(),
            ordinary_bytes: 0,
        }
    }

    fn queue(
        &self,
        bytes: Vec<u8>,
        focus: Option<Weak<()>>,
        budget: &Budget,
    ) -> Result<(), TrySendError<Vec<u8>>> {
        let Some(permit) = budget.reserve(bytes.len()) else {
            return Err(TrySendError::Full(bytes));
        };
        self.input
            .try_send(PtyInput {
                bytes,
                focus,
                _permit: permit,
            })
            .map_err(|err| match err {
                TrySendError::Disconnected(batch) => TrySendError::Disconnected(batch.bytes),
                TrySendError::Full(batch) => TrySendError::Full(batch.bytes),
            })
    }

    pub(super) fn command(&self, bytes: Vec<u8>) -> Result<(), TrySendError<Vec<u8>>> {
        self.queue(bytes, None, &self.user)
    }

    pub(super) fn reply(&mut self, bytes: Vec<u8>) {
        let bytes = if self.pending.is_empty() {
            match self.queue(bytes, None, &self.replies) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => return,
                Err(TrySendError::Full(input)) => input,
            }
        } else {
            bytes
        };

        if is_size(&bytes) {
            self.cancel_size();
        } else {
            if bytes.is_empty() || bytes.len() > REPLY_BYTES - self.ordinary_bytes {
                return;
            }
            self.ordinary_bytes += bytes.len();
            if let Some(last) = self.pending.back_mut()
                && !is_size(last)
                && last.len() + bytes.len() <= FRAME_LIMIT
            {
                last.extend_from_slice(&bytes);
                return;
            }
        }
        self.pending.push_back(bytes);
    }

    fn cancel_size(&mut self) {
        self.pending.retain(|bytes| !is_size(bytes));
    }

    fn flush(&mut self) {
        while let Some(bytes) = self.pending.pop_front() {
            let cost = if is_size(&bytes) { 0 } else { bytes.len() };
            match self.queue(bytes, None, &self.replies) {
                Ok(()) => self.ordinary_bytes -= cost,
                Err(TrySendError::Full(input)) => {
                    self.pending.push_front(input);
                    break;
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.pending.clear();
                    self.ordinary_bytes = 0;
                    break;
                }
            }
        }
    }
}

impl Pane {
    pub(super) fn flush_replies(&mut self) {
        if self.writer.pending.is_empty() {
            return;
        }

        if !self.host_replies() || !self.block.engine().is_some_and(Engine::reports_size) {
            self.writer.cancel_size();
        }

        self.writer.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outstanding_writes_charge_bytes_until_completion_and_leave_room_for_replies() {
        let (input, read) = mpsc::sync_channel(4);
        let mut writer = Writer::new(input);
        writer
            .queue(vec![0; USER_BYTES], None, &writer.user)
            .unwrap();
        let in_flight = read.try_recv().unwrap();
        assert!(matches!(
            writer.queue(vec![1], None, &writer.user),
            Err(TrySendError::Full(_))
        ));
        writer.reply(b"reply".to_vec());
        assert_eq!(read.try_recv().unwrap().bytes, b"reply");
        drop(in_flight);
        writer.queue(vec![1], None, &writer.user).unwrap();
    }

    #[test]
    fn a_full_reply_budget_reserves_the_latest_size_and_recovers_after_drain() {
        let (input, read) = mpsc::sync_channel(1);
        let mut writer = Writer::new(input);
        writer.reply(b"busy".to_vec());
        for _ in 0..INPUT_QUEUE {
            writer.reply(vec![b'x'; FRAME_LIMIT]);
        }
        writer.reply(b"over budget".to_vec());
        writer.reply(b"\x1b[48;24;80;456;720t".to_vec());
        writer.reply(b"\x1b[48;40;120;760;1080t".to_vec());
        assert_eq!(read.try_recv().unwrap().bytes, b"busy");
        for _ in 0..INPUT_QUEUE {
            writer.flush();
            assert_eq!(read.try_recv().unwrap().bytes, vec![b'x'; FRAME_LIMIT]);
        }
        writer.reply(b"accepted".to_vec());
        writer.flush();
        assert_eq!(read.try_recv().unwrap().bytes, b"\x1b[48;40;120;760;1080t");
        writer.flush();
        assert_eq!(read.try_recv().unwrap().bytes, b"accepted");
    }
}
