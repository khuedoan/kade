//! A complete host revision indexed once for all of its views.

use super::ServerRun;
use crate::session::{SessionEngines, SessionIndex, SessionScope, SessionSnapshot};
use crate::workspace::BlockView;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::pane_display_name;
use kade_protocol::{BlockId, SessionId, WindowId};
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

/// The wire snapshot and its immutable display projection.
pub struct HostSnapshot {
    pub(crate) snapshot: Arc<WorkspaceSnapshot>,
    pub(crate) run: Arc<ServerRun>,
    pub(crate) sessions: SessionIndex,
    windows_by_id: HashMap<WindowId, usize>,
    by_block: HashMap<BlockId, usize>,
    by_name: HashMap<Box<str>, usize>,
    display: Box<[Display]>,
}

struct Display {
    owner: Option<(usize, usize)>,
    title: String,
}

impl Deref for HostSnapshot {
    type Target = WorkspaceSnapshot;

    fn deref(&self) -> &Self::Target {
        &self.snapshot
    }
}

impl From<WorkspaceSnapshot> for HostSnapshot {
    fn from(snapshot: WorkspaceSnapshot) -> Self {
        Arc::new(snapshot).into()
    }
}

impl From<Arc<WorkspaceSnapshot>> for HostSnapshot {
    fn from(snapshot: Arc<WorkspaceSnapshot>) -> Self {
        let mut engines = SessionEngines::default();
        let host = Self::project(snapshot, None, &engines);
        let _metadata = engines.install(&host);
        host
    }
}

impl HostSnapshot {
    pub(super) fn project_live(
        snapshot: WorkspaceSnapshot,
        previous: Option<&Self>,
        engines: &SessionEngines,
    ) -> Arc<Self> {
        let previous =
            previous.filter(|old| old.catalog.version.epoch == snapshot.catalog.version.epoch);
        Arc::new(Self::project(Arc::new(snapshot), previous, engines))
    }

    fn project(
        snapshot: Arc<WorkspaceSnapshot>,
        previous: Option<&Self>,
        engines: &SessionEngines,
    ) -> Self {
        let panes = &snapshot.catalog.terminals;
        let mut by_block = HashMap::with_capacity(panes.len());
        let mut by_name = HashMap::with_capacity(panes.len());
        for (row, pane) in panes.iter().enumerate() {
            by_block.insert(pane.block_id, row);
            by_name.insert(Box::from(pane.name.as_str()), row);
        }

        let mut owners = vec![None; panes.len()];
        let mut windows_by_id = HashMap::with_capacity(snapshot.windows.len());
        for (window, entry) in snapshot.windows.iter().enumerate() {
            windows_by_id.insert(entry.id, window);
            for (position, block) in entry.layout.blocks.iter().enumerate() {
                owners[by_block[block]] = Some((window, position));
            }
        }

        let sessions = SessionIndex::project(&snapshot, &owners, previous, engines);
        let display = owners
            .into_iter()
            .enumerate()
            .map(|(row, owner)| {
                let position = owner.map_or(row, |(_, position)| position);
                Display {
                    owner,
                    title: pane_display_name(&panes[row].name, Some(position)).into_owned(),
                }
            })
            .collect();

        Self {
            snapshot,
            sessions,
            run: previous.map_or_else(Arc::default, |old| Arc::clone(&old.run)),
            windows_by_id,
            by_block,
            by_name,
            display,
        }
    }

    /// A session retains its own revision across unrelated server changes.
    #[must_use]
    pub fn session(&self, id: Option<SessionId>) -> Option<&Arc<SessionSnapshot>> {
        self.sessions.get(SessionScope::from(id))
    }

    /// Windows in host order, with block IDs in layout order.
    #[must_use]
    pub fn tabs(&self) -> &[WindowView] {
        &self.windows
    }

    pub(crate) fn tab(&self, id: WindowId) -> Option<&WindowView> {
        Some(&self.windows[*self.windows_by_id.get(&id)?])
    }

    fn view(&self, row: usize) -> BlockView<'_> {
        let pane = &self.catalog.terminals[row];
        BlockView {
            process: pane.process(self.catalog.version.epoch),
            name: &pane.name,
            title: &self.display[row].title,
            label: pane.label.as_deref(),
        }
    }

    /// Terminal views in catalog order.
    pub fn terminals(&self) -> impl Iterator<Item = BlockView<'_>> {
        (0..self.display.len()).map(|row| self.view(row))
    }

    pub(crate) fn terminal_scope(&self, id: BlockId) -> Option<SessionScope> {
        Some(SessionScope::from(
            self.catalog.terminals[*self.by_block.get(&id)?].session,
        ))
    }

    pub(crate) fn named(&self, name: &str) -> Option<BlockView<'_>> {
        Some(self.view(*self.by_name.get(name)?))
    }

    pub(crate) fn block(&self, id: BlockId) -> Option<BlockView<'_>> {
        Some(self.view(*self.by_block.get(&id)?))
    }

    /// The selected block and its display name before its first screen arrives.
    #[must_use]
    pub fn focused(&self, window: &WindowView) -> Option<BlockView<'_>> {
        self.block(window.focus.focused_block_id)
    }

    /// The tab and position of a placed block.
    #[must_use]
    pub fn owner(&self, block: BlockId) -> Option<(&WindowView, usize)> {
        let (window, position) = self.display[*self.by_block.get(&block)?].owner?;
        Some((&self.windows[window], position))
    }
}
