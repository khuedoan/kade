//! One duplex workspace stream per host. A document owns one bounded invalidation queue.

use super::Host;
use crate::Stream;
use crate::api::WorkspaceReply;
use async_channel::{Receiver, Sender};
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::api::request::{ApiRequest, FilesystemRequest};
use kade_protocol::filesystem::{MAX_WATCH_PATHS, host_path};
use kade_protocol::frame;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;
use std::{io, thread};

#[derive(Clone, Default)]
pub(super) struct Watches(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    paths: BTreeMap<Arc<str>, Subscription>,
    wake: Option<mpsc::SyncSender<()>>,
}

#[derive(Default)]
struct Subscription {
    ready: bool,
    views: Vec<Sender<()>>,
}

impl Subscription {
    fn invalidate(&mut self) {
        self.ready = true;
        for tx in &self.views {
            let _pending = tx.try_send(());
        }
    }
}

impl State {
    fn prune(&mut self) {
        self.paths.retain(|_, entry| !entry.views.is_empty());
    }
}

/// Keep a path subscribed until its last view closes.
pub struct FileWatch {
    path: Arc<str>,
    changes: Receiver<()>,
    watches: Watches,
}

impl FileWatch {
    /// One signal after registration and one for each batch of changes.
    #[must_use]
    pub const fn changes(&self) -> &Receiver<()> {
        &self.changes
    }
}

impl Drop for FileWatch {
    fn drop(&mut self) {
        self.changes.close();
        let mut state = self.watches.state();
        if let Some(list) = state.paths.get_mut(&self.path) {
            list.views.retain(|tx| !tx.is_closed());
            if list.views.is_empty()
                && let Some(wake) = &state.wake
            {
                let _pending = wake.try_send(());
            }
        }
    }
}

impl Host {
    /// Subscribe to file changes without publishing the path to other clients.
    #[must_use]
    pub fn watch_file(&self, path: Arc<str>) -> FileWatch {
        let (tx, changes) = async_channel::bounded(1);
        let watch = FileWatch {
            path: Arc::clone(&path),
            changes,
            watches: self.watches.clone(),
        };
        let mut state = self.watches.state();
        if host_path(&path).is_err()
            || (state.paths.len() >= MAX_WATCH_PATHS && !state.paths.contains_key(&path))
        {
            let _pending = tx.try_send(());
            return watch;
        }
        let list = state.paths.entry(path).or_default();
        if list.ready {
            let _pending = tx.try_send(());
        }
        list.views.push(tx);
        if let Some(wake) = &state.wake {
            let _pending = wake.try_send(());
            drop(state);
        } else {
            let (wake, rx) = mpsc::sync_channel(1);
            state.wake = Some(wake.clone());
            drop(state);
            let host = self.clone();
            thread::spawn(move || host.run_watches(&wake, &rx));
        }
        watch
    }

    fn run_watches(&self, wake: &mpsc::SyncSender<()>, rx: &mpsc::Receiver<()>) {
        let command = ApiRequest::Filesystem(FilesystemRequest::Watch);
        let mut delay = 1;
        loop {
            {
                let mut state = self.watches.state();
                state.prune();
                if state.paths.is_empty() {
                    state.wake = None;
                    return;
                }
                drop(state);
            }
            match self
                .streaming_request(&command, ProtocolPolicy::Exact)
                .and_then(WorkspaceReply::into_stream)
            {
                Ok(stream) => {
                    self.watches.session(stream, wake, rx);
                    delay = 1;
                }
                Err(error) => {
                    tracing::debug!(%error, "Cannot open file change stream");
                    {
                        let mut state = self.watches.state();
                        for entry in state.paths.values_mut().filter(|entry| !entry.ready) {
                            entry.invalidate();
                        }
                    }
                    let _retry = rx.recv_timeout(Duration::from_secs(delay));
                    delay = (delay * 2).min(30);
                }
            }
        }
    }
}

impl Watches {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().expect("file subscriptions")
    }

    fn session(
        &self,
        Stream { mut read, write }: Stream,
        wake: &mpsc::SyncSender<()>,
        rx: &mpsc::Receiver<()>,
    ) {
        let closed = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                while let Ok((b'm', bytes)) = frame::read_frame(&mut read) {
                    let Ok(path) = str::from_utf8(&bytes) else {
                        break;
                    };
                    let mut state = self.state();
                    if let Some(entry) = state.paths.get_mut(path) {
                        entry.invalidate();
                    }
                }
                closed.store(true, Ordering::Release);
                let _pending = wake.try_send(());
            });
            drop(self.subscribe(write, rx, &closed));
        });
    }

    fn subscribe(
        &self,
        mut write: Box<dyn io::Write + Send>,
        rx: &mpsc::Receiver<()>,
        closed: &AtomicBool,
    ) -> io::Result<()> {
        let mut sent = BTreeSet::new();
        while !closed.load(Ordering::Acquire) {
            let paths: BTreeSet<_> = {
                let mut state = self.state();
                state.prune();
                state.paths.keys().cloned().collect()
            };
            if paths.is_empty() {
                return frame::write_frame(&mut write, b'x', &[]);
            }
            for path in sent.difference(&paths) {
                frame::write_frame(&mut write, b'-', path.as_bytes())?;
            }
            for path in paths.difference(&sent) {
                frame::write_frame(&mut write, b'+', path.as_bytes())?;
            }
            sent = paths;
            if rx.recv().is_err() {
                break;
            }
        }
        Ok(())
    }
}
