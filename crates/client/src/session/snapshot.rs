//! Publish a session only when its structure or resources change.

use super::SessionScope;
use crate::block::BlockTracker;
use crate::host::HostSnapshot;
use kade_protocol::api::block::{BlockDescriptor, BlockLocation, BlockMetadata};
use kade_protocol::api::catalog::{CatalogVersion, WorkspaceSnapshot};
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::WindowView;
use kade_protocol::{BlockId, ProcessRef, WindowId};
use std::collections::HashMap;
use std::sync::Arc;

/// A session can be observed independently of another session on the same server.
/// The ungrouped windows and blocks form the scope with no session ID.
pub struct SessionSnapshot {
    version: CatalogVersion,
    structure: Structure,
}

#[derive(Default, PartialEq)]
struct Structure {
    session: Option<SessionView>,
    windows: Vec<WindowView>,
    window_indices: HashMap<WindowId, usize>,
    blocks: BlockTracker,
}

impl SessionSnapshot {
    /// Last server revision that changed this session.
    #[must_use]
    pub const fn version(&self) -> CatalogVersion {
        self.version
    }

    /// The session's identity and name, or no session for ungrouped resources.
    #[must_use]
    pub const fn session(&self) -> Option<&SessionView> {
        self.structure.session.as_ref()
    }

    /// All the layouts of this session, in server order.
    #[must_use]
    pub fn windows(&self) -> &[WindowView] {
        &self.structure.windows
    }

    /// Window selected by this session rather than by a particular app window.
    #[must_use]
    pub fn active_window(&self) -> Option<WindowId> {
        Some(self.windows().iter().find(|w| w.focus.is_active)?.id)
    }

    /// All resources owned by this session, including detached blocks.
    #[must_use]
    pub const fn blocks(&self) -> &BlockTracker {
        &self.structure.blocks
    }

    /// A resource without a layout also keeps a session in use.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.windows().is_empty() && self.blocks().ids().is_empty()
    }

    /// Find a window in this session by ID.
    #[must_use]
    pub fn window(&self, id: WindowId) -> Option<&WindowView> {
        self.windows().get(*self.structure.window_indices.get(&id)?)
    }

    pub(crate) fn process(&self, block: BlockId) -> Option<ProcessRef> {
        let BlockMetadata::Terminal { process, .. } = self.blocks().get(block)?.metadata else {
            return None;
        };
        Some(process)
    }

    pub(crate) fn project(
        snapshot: &WorkspaceSnapshot,
        owners: &[Option<(usize, usize)>],
        previous: Option<&HostSnapshot>,
    ) -> impl Iterator<Item = (SessionScope, Arc<Self>)> {
        let catalog = &snapshot.catalog;
        let mut structures = HashMap::with_capacity(catalog.sessions.len() + 1);
        structures.insert(SessionScope::Ungrouped, Structure::default());
        for session in &catalog.sessions {
            structures.insert(
                SessionScope::Named(session.id),
                Structure {
                    session: Some(session.clone()),
                    ..Structure::default()
                },
            );
        }
        for window in &snapshot.windows {
            let structure = structures
                .entry(SessionScope::from(window.session))
                .or_default();
            structure
                .window_indices
                .insert(window.id, structure.windows.len());
            structure.windows.push(window.clone());
        }
        for (resource, owner) in catalog.terminals.iter().zip(owners) {
            let location = owner
                .and_then(|(window, index)| BlockLocation::at(&snapshot.windows[window], index));
            let block = BlockDescriptor::terminal(
                resource,
                resource.process(catalog.version.epoch),
                location,
            );
            structures
                .entry(SessionScope::from(resource.session))
                .or_default()
                .blocks
                .insert(block);
        }
        for service in &catalog.services {
            structures
                .entry(SessionScope::from(service.session))
                .or_default()
                .blocks
                .insert(service.clone().into());
        }

        structures.into_iter().map(move |(id, structure)| {
            let prior = previous.and_then(|host| host.session(id.id()));
            let view = match prior {
                Some(old) if old.structure == structure => Arc::clone(old),
                _ => Arc::new(Self {
                    version: catalog.version,
                    structure,
                }),
            };
            (id, view)
        })
    }
}
