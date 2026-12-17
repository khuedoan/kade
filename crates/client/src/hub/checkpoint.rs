//! Persist the latest confirmed structure and a client's view settings for one host.

use crate::host::Host;
use crate::workspace::Workspace;
use crate::{Error, Result};
use kade_protocol::WindowId;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::validation::CatalogError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use uuid::Uuid;

const MAX_SNAPSHOT_BYTES: u64 = 1024 * 1024;
const SNAPSHOT_VERSION: u32 = 12;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<P> {
    version: u32,
    target: String,
    state: Checkpoint<P>,
}

/// Local settings for one confirmed window.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TabState {
    /// Host window shown in the tab.
    pub id: WindowId,
    /// Suppress activity notifications.
    pub muted: bool,
    /// Flag the tab for a later visit.
    pub unread: bool,
}

/// A validated host revision with client-specific presentation preferences.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint<P> {
    /// Confirmed workspace, without provisional edits.
    pub structure: Arc<WorkspaceSnapshot>,
    /// Tabs open in this view and tabs with shared mute or unread marks.
    pub tabs: Vec<TabState>,
    /// Tab selected on this client.
    pub active: Option<WindowId>,
    /// Settings owned by the client that opened this store.
    pub preferences: P,
}

impl<P> Checkpoint<P> {
    /// Capture the confirmed tabs for another view or a later restart.
    /// A provisional tab cannot become the saved selection.
    #[must_use]
    pub fn capture(
        tracker: &Workspace,
        tabs: impl Iterator<Item = TabState>,
        current: WindowId,
        preferences: P,
    ) -> Option<Self> {
        let workspace = tracker.workspace()?;
        let tabs = tabs
            .filter(|t| tracker.tab(t.id).is_some())
            .collect::<Vec<_>>();
        Some(Self {
            structure: Arc::clone(&workspace.snapshot),
            active: tabs.iter().any(|t| t.id == current).then_some(current),
            tabs,
            preferences,
        })
    }

    fn validate(&self) -> Result<()> {
        if self.structure.catalog.protocol != WORKSPACE_PROTOCOL {
            return Err(CatalogError::Invalid("checkpoint protocol").into());
        }
        self.structure.validate()?;

        let mut ids = BTreeSet::new();
        for tab in &self.tabs {
            if !ids.insert(tab.id) || !self.structure.windows.iter().any(|w| w.id == tab.id) {
                return Err(CatalogError::Invalid("checkpoint tab").into());
            }
        }
        if self.active.is_some_and(|id| !ids.contains(&id)) {
            return Err(CatalogError::Invalid("checkpoint selection").into());
        }
        Ok(())
    }
}

/// Saves are serialized. A new request replaces the waiting request only.
/// Dropping the writer flushes the last request before another process can write.
pub struct CheckpointWriter<P> {
    pending: async_channel::Sender<Checkpoint<P>>,
    worker: Option<JoinHandle<()>>,
}

impl<P> CheckpointWriter<P> {
    /// Save the last confirmed host revision. A pending launch cannot create a saved tab.
    pub fn save(
        &self,
        tracker: &Workspace,
        tabs: impl Iterator<Item = TabState>,
        current: WindowId,
        preferences: P,
    ) {
        let Some(state) = Checkpoint::capture(tracker, tabs, current, preferences) else {
            return;
        };
        if self.pending.force_send(state).is_err() {
            tracing::error!("Checkpoint writer stopped");
        }
    }
}

impl<P> Drop for CheckpointWriter<P> {
    fn drop(&mut self) {
        self.pending.close();
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("Checkpoint writer panicked");
        }
    }
}

/// An absent writer means another client holds the lock or the store is read-only.
pub type Restore<P> = (Option<Checkpoint<P>>, Option<CheckpointWriter<P>>);

/// Load one host's saved view from this application's state directory.
///
/// Only the owner of the private lock can update the file. The owner keeps a
/// damaged or unsupported file under another name and starts again.
///
/// # Errors
/// Return a file error. Without the lock, also reject an unreadable checkpoint.
pub fn open<P: Serialize + DeserializeOwned + Send + 'static>(
    host: &Host,
    directory: &Path,
) -> Result<Restore<P>> {
    let target = host.identity();
    let id = Uuid::new_v5(&Uuid::NAMESPACE_URL, target.as_bytes());
    Store {
        path: directory.join(format!("{id}.json")),
        target: target.to_owned(),
    }
    .restore()
}

#[derive(Clone)]
struct Store {
    path: PathBuf,
    target: String,
}

impl Store {
    fn lock(&self) -> io::Result<File> {
        kade_paths::lock(&self.path.with_extension("lock"))
    }

    fn restore<P: Serialize + DeserializeOwned + Send + 'static>(self) -> Result<Restore<P>> {
        kade_paths::private_directory(self.path.parent().expect("checkpoint has a directory"))?;
        let Ok(lock) = self.lock() else {
            return Ok((self.load()?, None));
        };
        let saved = match self.load() {
            Err(error) if !matches!(error, Error::Io(_)) => {
                tracing::warn!(%error, "Set aside an unreadable checkpoint");
                fs::rename(&self.path, self.path.with_extension("unreadable"))?;
                None
            }
            loaded => loaded?,
        };
        let writer = self
            .writer(lock)
            .inspect_err(|_| tracing::warn!("Cannot start checkpoint writer"))
            .ok();
        Ok((saved, writer))
    }

    fn load<P: DeserializeOwned>(&self) -> Result<Option<Checkpoint<P>>> {
        let Some(bytes) = kade_paths::read_private(&self.path, MAX_SNAPSHOT_BYTES)? else {
            return Ok(None);
        };
        let snapshot: Snapshot<P> = serde_json::from_slice(&bytes)?;
        if snapshot.version != SNAPSHOT_VERSION {
            return Err(CatalogError::Invalid("checkpoint version").into());
        }
        if snapshot.target != self.target {
            return Err(CatalogError::Invalid("checkpoint host").into());
        }

        snapshot.state.validate()?;
        Ok(Some(snapshot.state))
    }

    fn writer<P: Serialize + Send + 'static>(self, lock: File) -> io::Result<CheckpointWriter<P>> {
        let (pending, states) = async_channel::bounded(1);
        let worker = thread::Builder::new()
            .name("kade-checkpoint".into())
            .spawn(move || {
                let _lock = lock;
                while let Ok(state) = states.recv_blocking() {
                    if self.save(state).is_err() {
                        tracing::warn!("Cannot save checkpoint");
                    }
                }
            })?;

        Ok(CheckpointWriter {
            pending,
            worker: Some(worker),
        })
    }

    fn save<P: Serialize>(&self, state: Checkpoint<P>) -> Result<()> {
        state.validate()?;
        let snapshot = Snapshot {
            version: SNAPSHOT_VERSION,
            target: self.target.clone(),
            state,
        };

        kade_paths::replace_private(&self.path, |file| {
            serde_json::to_writer(&mut *file, &snapshot)?;
            if file.stream_position()? > MAX_SNAPSHOT_BYTES {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "Checkpoint is too large",
                ));
            }
            Ok(())
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
