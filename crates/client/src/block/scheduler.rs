//! Bound terminal handshakes, finite preview reads and control connections.
use kade_protocol::api::block::BlockKind;
use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::Duration;

const GLOBAL: usize = 12;
const USER_RESERVE: usize = 2;
const ROUND: u64 = GLOBAL as u64;
const CHECK_CANCEL: Duration = Duration::from_millis(100);

/// The reason for opening a connection, in admission order.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Priority {
    /// An action the user requested now.
    User,
    /// Restore a view or rejoin after a disconnect.
    Resume,
    /// Poll a saved host or retry after backoff.
    Scheduled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Service {
    Provider(BlockKind),
    Metadata,
}

impl Service {
    const fn limit(self) -> usize {
        match self {
            Self::Provider(BlockKind::Terminal) => 4,
            Self::Metadata | Self::Provider(_) => 2,
        }
    }
}

struct Attempt {
    id: u64,
    host: Arc<str>,
    service: Service,
    priority: Priority,
}

impl Attempt {
    fn uses_user_reserve(&self) -> bool {
        self.priority == Priority::User && self.service != Service::Provider(BlockKind::Filesystem)
    }
}

struct Pending {
    attempt: Attempt,
    queued_at: u64,
    ready: mpsc::Sender<()>,
}

#[derive(Default)]
struct BlockOpenScheduler {
    sequence: u64,
    grants: u64,
    running: Vec<Attempt>,
    waiting: VecDeque<Pending>,
}

impl BlockOpenScheduler {
    fn enqueue(
        &mut self,
        host: Arc<str>,
        service: Service,
        priority: Priority,
    ) -> (u64, mpsc::Receiver<()>) {
        let (ready, receiver) = mpsc::channel();
        self.sequence += 1;
        let id = self.sequence;
        self.waiting.push_back(Pending {
            attempt: Attempt {
                id,
                host,
                service,
                priority,
            },
            queued_at: self.grants,
            ready,
        });
        self.admit();
        (id, receiver)
    }

    fn eligible(&self, next: &Attempt) -> bool {
        let limit = next.service.limit();
        let same_host = self
            .running
            .iter()
            .filter(|job| job.host == next.host && job.service == next.service);
        same_host.clone().count() < limit
            && (next.priority == Priority::User
                || same_host
                    .filter(|job| job.priority != Priority::User)
                    .count()
                    < limit - 1)
            && (next.uses_user_reserve()
                || self
                    .running
                    .iter()
                    .filter(|job| !job.uses_user_reserve())
                    .count()
                    < GLOBAL - USER_RESERVE)
    }

    fn admit(&mut self) {
        while self.running.len() < GLOBAL {
            let Some((index, _)) = self
                .waiting
                .iter()
                .enumerate()
                .filter(|(_, entry)| self.eligible(&entry.attempt))
                .min_by_key(|(_, entry)| {
                    let recent = self.grants - entry.queued_at < ROUND;
                    recent.then_some(entry.attempt.priority)
                })
            else {
                break;
            };
            let next = self.waiting.remove(index).expect("selected attempt");
            if next.ready.send(()).is_ok() {
                self.running.push(next.attempt);
                self.grants += 1;
            }
        }
    }

    fn release(&mut self, id: u64) {
        if let Some(slot) = self.running.iter().position(|job| job.id == id) {
            self.running.swap_remove(slot);
        } else {
            self.waiting.retain(|entry| entry.attempt.id != id);
        }
        self.admit();
    }
}

static QUEUE: LazyLock<Mutex<BlockOpenScheduler>> = LazyLock::new(Mutex::default);

pub(crate) struct Permit(u64);

impl Drop for Permit {
    fn drop(&mut self) {
        QUEUE.lock().expect("connection queue").release(self.0);
    }
}

pub(crate) fn attempt<T>(
    host: &Arc<str>,
    service: Service,
    priority: Priority,
    active: impl Fn() -> bool,
    open: impl FnOnce() -> T,
) -> Option<T> {
    let _permit = acquire(host, service, priority, active)?;
    Some(open())
}

pub(crate) fn acquire(
    host: &Arc<str>,
    service: Service,
    priority: Priority,
    mut active: impl FnMut() -> bool,
) -> Option<Permit> {
    if !active() {
        return None;
    }
    let (id, ready) =
        QUEUE
            .lock()
            .expect("connection queue")
            .enqueue(Arc::clone(host), service, priority);
    let permit = Permit(id);
    loop {
        match ready.recv_timeout(CHECK_CANCEL) {
            Ok(()) => return active().then_some(permit),
            Err(mpsc::RecvTimeoutError::Timeout) if active() => {}
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests;
