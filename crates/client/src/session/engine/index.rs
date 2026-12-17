use super::{
    Live, MetadataFrame, PendingSessions, SessionEngine, SessionEngines, SessionHandle,
    SessionMetadata, Viewers,
};
use crate::host::{HostSnapshot, SessionFeed};
use crate::session::{SessionScope, SessionSnapshot};
use kade_protocol::api::activity::MetadataSnapshot;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::WindowView;
use kade_protocol::{BootId, SessionId, WindowId};
use std::collections::HashMap;
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

pub(crate) struct SessionIndex {
    entries: HashMap<SessionScope, Replica>,
    pending: Arc<Mutex<PendingSessions>>,
}

struct Replica {
    snapshot: Arc<SessionSnapshot>,
    handle: SessionHandle,
}

pub(crate) struct LiveSession<'host> {
    host: &'host HostSnapshot,
    state: SessionState<'host>,
}

enum SessionState<'host> {
    Listed {
        engine: MutexGuard<'host, SessionEngine>,
        snapshot: &'host SessionSnapshot,
    },
    AwaitingCatalog {
        id: SessionId,
        pending: MutexGuard<'host, PendingSessions>,
    },
}

impl SessionIndex {
    pub(crate) fn project(
        snapshot: &WorkspaceSnapshot,
        owners: &[Option<(usize, usize)>],
        previous: Option<&HostSnapshot>,
        engines: &SessionEngines,
    ) -> Self {
        let entries = SessionSnapshot::project(snapshot, owners, previous)
            .map(|(scope, snapshot)| {
                let handle = engines.entries.get(&scope).cloned().unwrap_or_default();
                (scope, Replica { snapshot, handle })
            })
            .collect();
        Self {
            entries,
            pending: Arc::clone(&engines.pending),
        }
    }

    pub(crate) fn get(&self, scope: SessionScope) -> Option<&Arc<SessionSnapshot>> {
        Some(&self.entries.get(&scope)?.snapshot)
    }

    pub(super) fn for_each_viewer_set(&self, mut update: impl FnMut(&mut Viewers)) {
        update(&mut self.pending.lock().expect("pending sessions").viewers);
        for replica in self.entries.values() {
            update(&mut replica.handle.lock().viewers);
        }
    }

    pub(super) fn engine(&self, scope: SessionScope) -> Option<MutexGuard<'_, SessionEngine>> {
        Some(self.entries.get(&scope)?.handle.lock())
    }
}

impl<'host> LiveSession<'host> {
    pub(crate) fn listed(host: &'host HostSnapshot, scope: SessionScope) -> Option<Self> {
        let replica = host.sessions.entries.get(&scope)?;
        let engine = replica.handle.lock();
        let current = engine.live.as_ref()?;
        if !ptr::eq(current.catalog.as_ptr(), Arc::as_ptr(&host.snapshot)) {
            return None;
        }
        Some(Self {
            host,
            state: SessionState::Listed {
                engine,
                snapshot: &replica.snapshot,
            },
        })
    }

    pub(crate) fn for_pending_window(
        host: &'host HostSnapshot,
        scope: SessionScope,
    ) -> Option<Self> {
        if let SessionScope::Named(id) = scope
            && host.sessions.get(scope).is_none()
        {
            let pending = host.sessions.pending.lock().expect("pending sessions");
            if !ptr::eq(pending.catalog.as_ptr(), Arc::as_ptr(&host.snapshot)) {
                return None;
            }
            return Some(Self {
                host,
                state: SessionState::AwaitingCatalog { id, pending },
            });
        }
        Self::listed(host, scope)
    }

    pub(crate) fn scope(&self) -> SessionScope {
        match &self.state {
            SessionState::Listed { snapshot, .. } => snapshot.session().map(|view| view.id).into(),
            SessionState::AwaitingCatalog { id, .. } => SessionScope::Named(*id),
        }
    }

    pub(crate) const fn snapshot(&self) -> Option<&'host SessionSnapshot> {
        match self.state {
            SessionState::Listed { snapshot, .. } => Some(snapshot),
            SessionState::AwaitingCatalog { .. } => None,
        }
    }

    pub(crate) fn window(&self, id: WindowId) -> Option<&'host WindowView> {
        self.snapshot()?.window(id)
    }

    pub(super) fn viewers(&mut self) -> &mut Viewers {
        match &mut self.state {
            SessionState::Listed { engine, .. } => &mut engine.viewers,
            SessionState::AwaitingCatalog { pending, .. } => &mut pending.viewers,
        }
    }

    pub(crate) const fn host(&self) -> &'host HostSnapshot {
        self.host
    }
}

impl SessionEngines {
    pub(crate) fn install(&mut self, host: &HostSnapshot) -> Option<SessionMetadata> {
        let version = host.catalog.version;
        self.metadata.retain_epoch(version.epoch);
        for (&scope, replica) in &host.sessions.entries {
            self.entries.insert(scope, replica.handle.clone());
        }
        let mut metadata_changed = false;
        for (&id, handle) in &self.entries {
            let mut engine = handle.lock();
            let next = host.sessions.get(id);
            let same_structure = match (&engine.live, next) {
                (Some(old), Some(new)) => Arc::ptr_eq(&old.snapshot, new),
                (None, None) => true,
                _ => false,
            };
            engine.live = next.map(|snapshot| Live {
                catalog: Arc::downgrade(&host.snapshot),
                snapshot: Arc::clone(snapshot),
            });
            if !same_structure {
                metadata_changed |= engine.reconcile_metadata(&self.metadata);
            }
        }
        self.relocate_viewers(host);
        self.entries.retain(|_, handle| {
            let mut engine = handle.lock();
            engine.publish();
            engine.live.is_some() || engine.feed.is_some() || !engine.viewers.is_empty()
        });
        metadata_changed.then(|| self.metadata())
    }

    pub(crate) fn update_metadata(
        &mut self,
        epoch: BootId,
        frame: MetadataSnapshot,
    ) -> Option<SessionMetadata> {
        if !self.metadata.replace(epoch, frame) {
            return None;
        }
        for handle in self.entries.values() {
            handle.lock().reconcile_metadata(&self.metadata);
        }
        Some(self.metadata())
    }

    pub(crate) fn clear_metadata(&mut self) {
        self.metadata = MetadataFrame::default();
        for handle in self.entries.values() {
            handle.lock().metadata = Arc::default();
        }
    }

    fn metadata(&self) -> SessionMetadata {
        let mut rows = SessionMetadata::new();
        for handle in self.entries.values() {
            let engine = handle.lock();
            rows.extend(
                engine
                    .metadata
                    .iter()
                    .map(|(id, row)| (*id, Arc::clone(row))),
            );
        }
        rows
    }

    pub(crate) fn subscribe(&self, id: SessionScope) -> Option<SessionFeed> {
        self.entries.get(&id)?.lock().subscribe()
    }

    pub(crate) fn disconnect(&mut self) {
        self.pending.lock().expect("pending sessions").catalog = Weak::new();
        self.metadata = MetadataFrame::default();
        for handle in self.entries.values() {
            handle.lock().disconnect();
        }
    }

    pub(crate) fn close(&self) {
        let mut pending = self.pending.lock().expect("pending sessions");
        pending.catalog = Weak::new();
        pending.viewers.retire();
        drop(pending);

        for handle in self.entries.values() {
            let mut engine = handle.lock();
            engine.live = None;
            engine.feed = None;
            engine.viewers.retire();
        }
    }
}
