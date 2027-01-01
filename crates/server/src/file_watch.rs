//! Share native directory watches across private workspace streams.

use crate::Server;
use kade_paths::directories::watch_inputs;
use kade_protocol::filesystem::{MAX_WATCH_PATHS, host_path};
use kade_protocol::frame;
use kade_transport::local::UnixStream;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{io, mem, thread};

type Paths = BTreeSet<PathBuf>;
type Entries = Arc<Mutex<BTreeMap<String, Entry>>>;

#[derive(Default)]
pub(super) struct Watches(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    watcher: Option<RecommendedWatcher>,
    dirs: Paths,
    entries: Entries,
}

struct Entry {
    inputs: Paths,
    clients: Vec<Arc<Inbox>>,
}

enum Message {
    Wake,
    Frame(u8, Vec<u8>),
    Closed,
}

struct Inbox {
    dirty: Mutex<BTreeSet<String>>,
    tx: flume::Sender<Message>,
}

fn changed(entries: &Entries, event: &notify::Result<Event>) {
    if event
        .as_ref()
        .is_ok_and(|e| e.kind.is_access() && !e.need_rescan())
    {
        return;
    }
    for (name, entry) in &*entries.lock().expect("file watches") {
        if event.as_ref().is_ok_and(|e| {
            !e.need_rescan()
                && !e.paths.is_empty()
                && !e
                    .paths
                    .iter()
                    .any(|path| entry.inputs.iter().any(|file| file.starts_with(path)))
        }) {
            continue;
        }
        for client in &entry.clients {
            if client
                .dirty
                .lock()
                .expect("changed files")
                .insert(name.clone())
            {
                // Any queued message also drains the dirty set.
                drop(client.tx.try_send(Message::Wake));
            }
        }
    }
}

impl Registry {
    fn sync(&mut self) -> notify::Result<()> {
        let dirs: Paths = self
            .entries
            .lock()
            .expect("file watches")
            .values()
            .flat_map(|entry| &entry.inputs)
            .filter_map(|file| file.parent().map(Path::to_owned))
            .collect();
        if dirs == self.dirs {
            return Ok(());
        }
        if dirs.is_empty() {
            self.watcher = None;
            self.dirs.clear();
            return Ok(());
        }
        if self.watcher.is_none() {
            let entries = Arc::clone(&self.entries);
            self.watcher = Some(notify::recommended_watcher(move |event| {
                changed(&entries, &event);
            })?);
        }
        let mut paths = self
            .watcher
            .as_mut()
            .expect("initialized watcher")
            .paths_mut();
        for dir in self.dirs.difference(&dirs) {
            if let Err(error) = paths.remove(dir) {
                tracing::debug!(%error, "Cannot remove directory watch");
            }
        }
        let mut installed = dirs.clone();
        for dir in dirs.difference(&self.dirs) {
            if let Err(error) = paths.add(dir, RecursiveMode::NonRecursive) {
                installed.remove(dir);
                tracing::warn!(%error, "Cannot watch directory");
            }
        }
        self.dirs = installed;
        paths.commit()
    }
}

impl Watches {
    fn update(&self, name: &str, client: &Arc<Inbox>, add: bool) {
        let inputs = add.then(|| watch_inputs(Path::new(name)));
        let mut registry = self.0.lock().expect("watch registry");
        {
            let mut entries = registry.entries.lock().expect("file watches");
            if let Some(inputs) = inputs {
                let entry = entries.entry(name.to_owned()).or_insert_with(|| Entry {
                    inputs: Paths::new(),
                    clients: Vec::new(),
                });
                if !entry.clients.iter().any(|c| Arc::ptr_eq(c, client)) {
                    entry.clients.push(Arc::clone(client));
                }
                if entry.inputs == inputs {
                    return;
                }
                entry.inputs = inputs;
            } else if let Some(entry) = entries.get_mut(name) {
                entry.clients.retain(|c| !Arc::ptr_eq(c, client));
                if !entry.clients.is_empty() {
                    return;
                }
                entries.remove(name);
            }
        }
        // A backend can join the callback thread here. Release the entries lock first.
        if let Err(error) = registry.sync() {
            tracing::warn!(%error, "Cannot update directory watches");
            registry.watcher = None;
            registry.dirs.clear();
        }
    }
}

impl Server {
    pub(super) fn watch_files(&self, stream: &mut UnixStream) -> io::Result<()> {
        frame::write_frame(stream, b'r', &[])?;
        let mut reader = stream.try_clone()?;
        let (tx, rx) = flume::bounded(1);
        let client = Arc::new(Inbox {
            dirty: Mutex::default(),
            tx: tx.clone(),
        });
        let mut active = BTreeSet::new();
        let result = thread::scope(|scope| {
            scope.spawn(move || {
                while let Ok((op, data)) = frame::read_frame(&mut reader) {
                    if tx.send(Message::Frame(op, data)).is_err() {
                        return;
                    }
                }
                drop(tx.send(Message::Closed));
            });
            let result = self.send_changes(stream, &client, &rx, &mut active);
            drop(rx);
            drop(stream.shutdown(Shutdown::Read));
            result
        });
        for name in active {
            self.file_watches.update(&name, &client, false);
        }
        result
    }

    fn send_changes(
        &self,
        stream: &mut UnixStream,
        client: &Arc<Inbox>,
        rx: &flume::Receiver<Message>,
        active: &mut BTreeSet<String>,
    ) -> io::Result<()> {
        while !self.stopping.load(Ordering::Relaxed) {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Err(_) => continue,
                Ok(Message::Closed) => break,
                Ok(Message::Frame(b'x', data)) if data.is_empty() => break,
                Ok(Message::Frame(op, data)) => {
                    let name = String::from_utf8(data).map_err(io::Error::other)?;
                    host_path(&name).map_err(io::Error::other)?;
                    match op {
                        b'+' if active.contains(&name) => (),
                        b'+' if active.len() < MAX_WATCH_PATHS => {
                            self.file_watches.update(&name, client, true);
                            active.insert(name.clone());
                            frame::write_frame(stream, b'm', name.as_bytes())?;
                        }
                        b'-' => {
                            if active.remove(&name) {
                                self.file_watches.update(&name, client, false);
                            }
                        }
                        _ => return Err(io::ErrorKind::InvalidInput.into()),
                    }
                }
                Ok(Message::Wake) => thread::sleep(Duration::from_millis(75)),
            }
            let dirty = mem::take(&mut *client.dirty.lock().expect("changed files"));
            for name in dirty.intersection(active) {
                self.file_watches.update(name, client, true);
                frame::write_frame(stream, b'm', name.as_bytes())?;
            }
        }
        Ok(())
    }
}
