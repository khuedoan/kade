//! The current structure and the effects of adopting a confirmed revision.

use super::{Subscription, Workspace};
use crate::host::{HostSnapshot, TerminalPresentation};
use crate::terminal::recovery;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::WindowView;
use kade_protocol::names::valid_host_name;
use kade_protocol::{BlockId, BootId, ProcessRef, SessionId, WindowId};
use std::sync::Arc;

/// A block as presented in the host catalog, even when its content is not visible.
pub struct BlockView<'a> {
    /// Current process, including its run and persistent block identity.
    pub process: ProcessRef,
    /// Explicit display name, if set.
    pub label: Option<&'a str>,
    /// Terminal handle on this host.
    pub name: &'a str,
    /// Default title at the block's current position.
    pub title: &'a str,
}

impl<'a> BlockView<'a> {
    /// Display the explicit label where available.
    #[must_use]
    pub fn label(&self) -> &'a str {
        self.display_label(TerminalPresentation::default())
    }

    /// Prefer an explicit label, then the current title, then the catalog label.
    #[must_use]
    pub fn display_label(&self, display: TerminalPresentation<'a>) -> &'a str {
        self.label.or(display.title).unwrap_or(self.title)
    }
}

/// What a new catalog confirms about a viewer from the previous revision.
#[derive(Debug, PartialEq, Eq)]
pub enum BlockChange<'a> {
    /// The same block is still available with this optional label.
    Present(Option<&'a str>),
    /// The same block now belongs to a new host run.
    Restarted(Option<&'a str>),
    /// The host removed or replaced the block.
    Removed,
    /// The client has a launch that the host has not listed yet.
    Pending,
}

/// Both snapshots refer to one host. A view can apply this update without opening a stream.
pub struct SessionChange {
    previous: Subscription,
    latest: Arc<HostSnapshot>,
}

impl SessionChange {
    pub(super) const fn new(previous: Subscription, latest: Arc<HostSnapshot>) -> Self {
        Self { previous, latest }
    }

    /// The client received the first live revision of this connection.
    #[must_use]
    pub const fn reconnected(&self) -> bool {
        !matches!(self.previous, Subscription::Live(_))
    }

    /// The server process changed and old input must be discarded.
    #[must_use]
    pub fn restarted(&self) -> bool {
        self.previous
            .workspace()
            .is_some_and(|old| old.catalog.version.epoch != self.version().epoch)
    }

    /// The session list or window structure changed.
    #[must_use]
    pub fn regrouped(&self) -> bool {
        self.previous.workspace().is_none_or(|old| {
            old.catalog.sessions != self.latest.catalog.sessions || old.tabs() != self.latest.tabs()
        })
    }

    /// The host removed this session or could not confirm it after reconnecting.
    #[must_use]
    pub fn lost_session(&self, id: SessionId) -> bool {
        self.previous
            .live()
            .is_none_or(|catalog| catalog.sessions.iter().any(|s| s.id == id))
            && !self.latest.catalog.sessions.iter().any(|s| s.id == id)
    }

    /// The revision confirmed by this update.
    #[must_use]
    pub fn version(&self) -> &CatalogVersion {
        &self.latest.catalog.version
    }

    /// Compare a local viewer with the new host catalog. A handle can name a different block.
    pub fn block(
        &self,
        name: &str,
        previous: Option<ProcessRef>,
        opening: impl FnOnce() -> bool,
    ) -> BlockChange<'_> {
        if let Some(resource) = self.latest.named(name) {
            return match previous {
                None => BlockChange::Present(resource.label),
                Some(process) if process == resource.process => {
                    BlockChange::Present(resource.label)
                }
                Some(process) if recovery(process, Some(resource.process)).is_some() => {
                    BlockChange::Restarted(resource.label)
                }
                Some(_) => BlockChange::Removed,
            };
        }
        match self.previous.workspace() {
            Some(old) if old.named(name).is_none() => BlockChange::Pending,
            None if opening() => BlockChange::Pending,
            _ => BlockChange::Removed,
        }
    }
}

impl Workspace {
    /// Follow a new host request only while its block is still active in this revision.
    /// A later selection in the same delivery supersedes the request.
    #[must_use]
    pub fn requested_focus(
        &self,
        change: &SessionChange,
        current: WindowId,
    ) -> Option<&WindowView> {
        let Subscription::Live(latest) = &self.subscription else {
            return None;
        };
        if !Arc::ptr_eq(latest, &change.latest)
            || self.opening(current)
            || self.edits.writes.pending(current)
        {
            return None;
        }
        let previous = change.previous.live()?;
        let block = latest.catalog.focus_since(Some(&previous.version))?;
        let (entry, _) = latest.owner(block)?;
        (entry.focus.is_active
            && entry.focus.focused_block_id == block
            && !self.edits.writes.pending(entry.id))
        .then_some(entry)
    }

    /// Host-provided name, valid only during a live connection.
    #[must_use]
    pub fn reported_host(&self) -> Option<&str> {
        self.live()?
            .host_name
            .as_deref()
            .filter(|name| valid_host_name(name) && !name.trim().is_empty())
    }

    /// Confirmed window eligible for a live edit.
    #[must_use]
    pub fn live_window(&self, id: WindowId) -> Option<&WindowView> {
        self.live()?;
        self.tab(id)
    }

    /// Latest revision, including offline snapshots.
    #[must_use]
    pub fn version(&self) -> Option<&CatalogVersion> {
        Some(&self.workspace()?.catalog.version)
    }

    /// Revision that can admit a write.
    #[must_use]
    pub fn live_version(&self) -> Option<&CatalogVersion> {
        Some(&self.live()?.version)
    }

    /// Current process for a live resource.
    #[must_use]
    pub fn process(&self, name: &str) -> Option<ProcessRef> {
        self.live()?;
        Some(self.pane(name)?.process)
    }

    /// Resolve the exact process instance on the connected host.
    #[must_use]
    pub fn process_name(&self, address: ProcessRef) -> Option<&str> {
        let block = self.live_block(address.block)?;
        (block.process == address).then_some(block.name)
    }

    /// Hide an exited process until the next catalog, without affecting other viewers.
    pub fn exited(&mut self, address: ProcessRef) {
        self.edits.writes.retire_launch(address);
        if self.process_name(address).is_some() {
            self.exited.insert(address);
            self.movement.exited(address);
        }
    }

    /// Identify the process to display in a dormant tile.
    #[must_use]
    pub fn presented_process(
        &self,
        name: &str,
        previous: Option<ProcessRef>,
    ) -> Option<ProcessRef> {
        let named = self.pane(name);
        let Some(previous) = previous else {
            return Some(named?.process);
        };
        if named.is_some_and(|pane| pane.process.block != previous.block) {
            return None;
        }
        let current = self.live_block(previous.block).map(|pane| pane.process);
        if self
            .live_epoch()
            .is_some_and(|epoch| epoch != previous.boot)
            && current.is_none()
        {
            return None;
        }
        recovery(previous, current)
    }

    /// Connected host generation.
    #[must_use]
    pub fn live_epoch(&self) -> Option<BootId> {
        Some(self.live_version()?.epoch)
    }

    /// Confirmed sessions in host order, including an offline catalog.
    #[must_use]
    pub fn sessions(&self) -> Option<&[SessionView]> {
        Some(&self.workspace()?.catalog.sessions)
    }

    /// Sessions of the current live catalog.
    #[must_use]
    pub fn live_sessions(&self) -> Option<&[SessionView]> {
        Some(&self.live()?.sessions)
    }

    /// The connected host has at least one session.
    #[must_use]
    pub fn can_group_sessions(&self) -> bool {
        self.live_sessions()
            .is_some_and(|sessions| !sessions.is_empty())
    }

    /// Detached blocks also prevent deletion of an occupied session.
    #[must_use]
    pub fn empty_session(&self, id: SessionId) -> bool {
        self.connected()
            && self
                .workspace()
                .and_then(|host| host.session(Some(id)))
                .is_some_and(|session| session.is_empty())
    }

    /// Confirmed windows, including cached ones.
    #[must_use]
    pub fn tabs(&self) -> &[WindowView] {
        self.workspace().map_or(&[], HostSnapshot::tabs)
    }

    /// Live and offline resources in catalog order, excluding observed exits.
    pub fn terminals(&self) -> impl Iterator<Item = BlockView<'_>> {
        self.workspace()
            .into_iter()
            .flat_map(HostSnapshot::terminals)
            .filter(|pane| !self.exited.contains(&pane.process))
    }

    /// Resolve a stable block ID against the connected host. Exclude exited processes.
    #[must_use]
    pub fn live_block(&self, id: BlockId) -> Option<BlockView<'_>> {
        self.live()?;
        self.block(id)
    }

    /// The most recent confirmed state of a block, including an offline snapshot.
    #[must_use]
    pub fn block(&self, id: BlockId) -> Option<BlockView<'_>> {
        self.workspace()?
            .block(id)
            .filter(|b| !self.exited.contains(&b.process))
    }

    /// Look up the current block with this handle.
    #[must_use]
    pub fn pane(&self, name: &str) -> Option<BlockView<'_>> {
        self.workspace()?
            .named(name)
            .filter(|b| !self.exited.contains(&b.process))
    }

    /// Iterate over the latest confirmed windows.
    pub fn entries(&self) -> impl Iterator<Item = &WindowView> {
        self.tabs().iter()
    }

    /// The confirmed owner of a placed block.
    #[must_use]
    pub fn containing(&self, pane: &str) -> Option<&WindowView> {
        self.owner(self.pane(pane)?.process.block)
    }

    /// The confirmed window that owns this block, if placed.
    #[must_use]
    pub fn owner(&self, block: BlockId) -> Option<&WindowView> {
        Some(self.workspace()?.owner(block)?.0)
    }

    /// Preserve the requested session only until the window's creation is confirmed.
    #[must_use]
    pub fn window_session(&self, id: WindowId, requested: Option<SessionId>) -> Option<SessionId> {
        if self.workspace().is_none() || self.opening(id) {
            requested
        } else {
            self.tab(id)?.session
        }
    }

    /// The current display name of a session.
    #[must_use]
    pub fn session_name(&self, id: SessionId) -> Option<&str> {
        self.sessions()?
            .iter()
            .find(|session| session.id == id)
            .map(|session| session.name.as_str())
    }
}
