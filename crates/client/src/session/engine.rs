//! Own the live state of one session. Host snapshots hold read-only projections.

mod content;
mod index;
mod metadata;

use content::Viewers;
pub(crate) use content::{LiveTerminal, ViewId, Viewport};
pub(crate) use index::{LiveSession, SessionIndex};

#[cfg(test)]
pub(crate) use metadata::DisplayMetadata;
pub(crate) use metadata::SessionMetadata;

use super::{SessionScope, SessionSnapshot};
use crate::host::SessionFeed;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use metadata::MetadataFrame;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use tokio::sync::watch;

#[derive(Clone, Default)]
struct SessionHandle(Arc<Mutex<SessionEngine>>);

impl SessionHandle {
    fn lock(&self) -> MutexGuard<'_, SessionEngine> {
        self.0.lock().expect("session engine")
    }
}

#[derive(Default)]
pub(crate) struct SessionEngines {
    entries: HashMap<SessionScope, SessionHandle>,
    pending: Arc<Mutex<PendingSessions>>,
    metadata: MetadataFrame,
}

#[derive(Default)]
struct SessionEngine {
    live: Option<Live>,
    metadata: Arc<SessionMetadata>,
    feed: Option<watch::Sender<Option<Arc<SessionSnapshot>>>>,
    viewers: Viewers,
}

#[derive(Default)]
struct PendingSessions {
    catalog: Weak<WorkspaceSnapshot>,
    viewers: Viewers,
}

struct Live {
    catalog: Weak<WorkspaceSnapshot>,
    snapshot: Arc<SessionSnapshot>,
}

impl SessionEngine {
    fn disconnect(&mut self) {
        self.live = None;
        self.metadata = Arc::default();
        self.publish();
    }

    fn publish(&mut self) {
        self.feed.take_if(|feed| feed.is_closed());
        if let Some(feed) = &self.feed {
            let next = self.live.as_ref().map(|live| &live.snapshot);
            feed.send_if_modified(|previous| {
                match (previous.as_ref(), next) {
                    (None, None) => return false,
                    (Some(old), Some(new)) if Arc::ptr_eq(old, new) => return false,
                    _ => {}
                }
                *previous = next.cloned();
                true
            });
        }
    }

    fn subscribe(&mut self) -> Option<SessionFeed> {
        let current = &self.live.as_ref()?.snapshot;
        let feed = self
            .feed
            .get_or_insert_with(|| watch::Sender::new(Some(Arc::clone(current))));
        Some(SessionFeed::new(feed.subscribe()))
    }
}
