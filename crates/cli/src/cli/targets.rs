//! Use one catalog revision for every selector in a structural edit.

mod error;

use super::Destination;
use anyhow::{Context as _, Result, bail};
use error::Kind;
use kade_client::api::target;
use kade_protocol::api::block::TerminalResource;
use kade_protocol::api::catalog::{Catalog, WorkspaceSnapshot};
use kade_protocol::api::session::{SessionScope, SessionView};
use kade_protocol::api::window::{SplitAnchor, WindowView, move_anchor};
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use std::env;

pub(crate) use error::TargetError;

pub(super) fn resolve_session<'a>(
    sessions: impl IntoIterator<Item = &'a SessionView>,
    reference: &str,
) -> Result<SessionId, TargetError> {
    SessionView::resolve(sessions, reference)
        .map_err(|error| TargetError::from_lookup(Kind::Session, reference, error))
}

pub(super) fn resolve_window<'a>(
    windows: impl IntoIterator<Item = &'a WindowView>,
    reference: &str,
) -> Result<WindowId, TargetError> {
    target::window(windows, reference)
        .map_err(|error| TargetError::from_lookup(Kind::Window, reference, error))
}

pub(super) fn resource(catalog: &Catalog, id: BlockId) -> Result<&TerminalResource> {
    if let Some(terminal) = catalog.terminal(id) {
        return Ok(terminal);
    }
    if catalog
        .services
        .iter()
        .any(|service| service.block_id == id)
    {
        bail!("Block {id} is a service. Select a terminal pane.");
    }
    Err(TargetError::missing(Kind::Block, &id.to_string()).into())
}

pub(super) fn current_block() -> Result<Option<BlockId>> {
    env::var_os("KADE_BLOCK")
        .map(|value| {
            value
                .to_str()
                .and_then(|id| id.parse().ok())
                .context("Invalid KADE_BLOCK")
        })
        .transpose()
}

pub(super) struct Targets<'a> {
    destination: &'a Destination,
    snapshot: Option<WorkspaceSnapshot>,
}

impl<'a> Targets<'a> {
    pub(super) const fn new(destination: &'a Destination) -> Self {
        Self {
            destination,
            snapshot: None,
        }
    }

    pub(super) fn split_anchor(
        &mut self,
        first: ProcessRef,
        group_with: Option<&str>,
    ) -> Result<SplitAnchor<ProcessRef>> {
        let Some(reference) = group_with else {
            return Ok(SplitAnchor::Pane(first));
        };
        let second = self.terminal(reference)?;
        if first == second {
            bail!("Select two different panes to identify a split");
        }
        Ok(SplitAnchor::Group { first, second })
    }

    pub(super) fn snapshot(&mut self) -> Result<&WorkspaceSnapshot> {
        Ok(match &mut self.snapshot {
            Some(snapshot) => snapshot,
            slot => slot.insert(self.destination.catalog()?.first),
        })
    }

    pub(super) fn session(&mut self, reference: &str) -> Result<SessionId> {
        Ok(resolve_session(
            &self.snapshot()?.catalog.sessions,
            reference,
        )?)
    }

    pub(super) fn selected_session(&mut self, reference: Option<&str>) -> Result<SessionId> {
        if let Some(reference) = reference {
            return self.session(reference);
        }
        if let Some(block) = self.destination.current_block()? {
            return self
                .resource(block)?
                .session
                .context("The current block belongs to no named session");
        }
        match self.snapshot()?.catalog.sessions.as_slice() {
            [only] => Ok(only.id),
            [] => bail!("No sessions"),
            _ => bail!("Specify a session"),
        }
    }

    pub(super) fn focus_scope(&mut self, reference: Option<&str>) -> Result<SessionScope> {
        if let Some(reference) = reference {
            return self.session(reference).map(SessionScope::Named);
        }
        if let Some(block) = self.destination.current_block()? {
            return Ok(self.resource(block)?.session.into());
        }

        let snapshot = self.snapshot()?;
        let ungrouped = snapshot
            .windows
            .iter()
            .any(|window| window.session.is_none());
        match (snapshot.catalog.sessions.as_slice(), ungrouped) {
            ([only], false) => Ok(SessionScope::Named(only.id)),
            ([], true) => Ok(SessionScope::Ungrouped),
            ([], false) => bail!("No sessions or ungrouped windows"),
            _ => bail!("Specify --session or --ungrouped"),
        }
    }

    pub(super) fn window(&mut self, reference: &str) -> Result<WindowId> {
        Ok(resolve_window(&self.snapshot()?.windows, reference)?)
    }

    pub(super) fn windows(
        &mut self,
        references: impl IntoIterator<Item = String>,
    ) -> Result<Vec<WindowId>> {
        references
            .into_iter()
            .map(|reference| self.window(&reference))
            .collect()
    }

    pub(super) fn move_anchor(
        &mut self,
        selection: &[WindowId],
        reference: &str,
    ) -> Result<WindowId> {
        let windows = &self.snapshot()?.windows;
        let anchor = resolve_window(windows, reference)?;
        move_anchor(windows, selection, anchor)
            .map_err(|_| TargetError::outside_selection(reference))?;
        Ok(anchor)
    }

    pub(super) fn block(&mut self, reference: &str) -> Result<BlockId> {
        let catalog = &self.snapshot()?.catalog;
        Ok(target::block(catalog, reference)
            .map_err(|error| TargetError::from_lookup(Kind::Block, reference, error))?)
    }

    pub(super) fn resource(&mut self, id: BlockId) -> Result<&TerminalResource> {
        resource(&self.snapshot()?.catalog, id)
    }

    pub(super) fn window_for(&mut self, block: BlockId) -> Result<Option<WindowId>> {
        Ok(target::containing(&self.snapshot()?.windows, block).map(|window| window.id))
    }

    pub(super) fn placement(&mut self, block: BlockId) -> Result<WindowId> {
        self.window_for(block)?.context("The block is detached")
    }

    pub(super) fn terminal(&mut self, reference: &str) -> Result<ProcessRef> {
        let catalog = &self.snapshot()?.catalog;
        let block = target::block(catalog, reference)
            .map_err(|error| TargetError::from_lookup(Kind::Pane, reference, error))?;
        Ok(resource(catalog, block)?.process(catalog.version.epoch))
    }

    pub(super) fn process(&mut self, block: BlockId) -> Result<ProcessRef> {
        let epoch = self.snapshot()?.catalog.version.epoch;
        Ok(self.resource(block)?.process(epoch))
    }
}
