//! Validate resource identities and process bindings from the wire.

use crate::api::block::MAX_SERVICES;
use crate::api::catalog::{PlacementReceipt, WorkspaceSnapshot};
use crate::api::window::MAX_HOSTED_TERMINALS;
use crate::terminal;
use kade_session::validation::validate_ownership;
pub use kade_session::validation::{
    CatalogError, validate_focus, validate_sessions, validate_windows,
};
use std::collections::{HashMap, HashSet};

use std::result;
type Result<T> = result::Result<T, CatalogError>;

impl PlacementReceipt {
    /// Check the placement and process before the client acts on this result.
    ///
    /// # Errors
    /// Reject a different host run, an invalid layout or a terminal outside the destination.
    pub fn validate(&self) -> Result<()> {
        self.destination.validate()?;
        if self.version.epoch != self.terminal.process.boot {
            return Err(CatalogError::WrongRuntime);
        }
        if !terminal::valid_name(&self.terminal.name) {
            return Err(CatalogError::Invalid("terminal name"));
        }
        if !self
            .destination
            .layout
            .blocks
            .contains(&self.terminal.process.block)
        {
            return Err(CatalogError::Unplaced);
        }
        Ok(())
    }
}

impl WorkspaceSnapshot {
    /// Check the complete structure before mounting or caching a workspace.
    ///
    /// # Errors
    /// Reject missing blocks, inconsistent ownership, invalid focus or malformed layouts.
    pub fn validate(&self) -> Result<()> {
        let terminals = &self.catalog.terminals;
        if terminals.len() > MAX_HOSTED_TERMINALS || self.catalog.services.len() > MAX_SERVICES {
            return Err(CatalogError::Limit);
        }
        let sessions = validate_sessions(&self.catalog.sessions)?;
        let mut names = HashSet::with_capacity(terminals.len());
        let mut processes = HashSet::with_capacity(terminals.len());
        let mut owners = HashMap::with_capacity(terminals.len());
        for pane in terminals {
            if !terminal::valid_name(&pane.name) {
                return Err(CatalogError::Invalid("terminal name"));
            }
            if owners.insert(pane.block_id, pane.session).is_some() {
                return Err(CatalogError::Duplicate("catalog block ID"));
            }
            if !processes.insert(pane.process_id) {
                return Err(CatalogError::Duplicate("catalog process ID"));
            }
            if pane
                .session
                .as_ref()
                .is_some_and(|id| !sessions.contains(id))
            {
                return Err(CatalogError::Missing("block owner"));
            }
            if !names.insert(pane.name.as_str()) {
                return Err(CatalogError::Duplicate("terminal name"));
            }
        }
        let mut services = HashSet::with_capacity(self.catalog.services.len());
        for service in &self.catalog.services {
            if owners.contains_key(&service.block_id) || !services.insert(service.block_id) {
                return Err(CatalogError::Duplicate("catalog block ID"));
            }
            if service.session.is_some_and(|id| !sessions.contains(&id)) {
                return Err(CatalogError::Missing("service owner"));
            }
        }
        super::window::validate_file_windows(&self.catalog.file_windows, &self.windows, |id| {
            owners.contains_key(id) || services.contains(id)
        })?;
        if self.catalog.file_windows.iter().any(|window| {
            window.revision == 0
                || window.revision > self.catalog.version.revision
                || window.session.is_some_and(|id| !sessions.contains(&id))
        }) {
            return Err(CatalogError::Invalid("file window version or session"));
        }
        validate_focus(&self.windows)?;
        validate_ownership(&sessions, &self.windows, |tab, block| {
            let owner = owners.get(block).ok_or(CatalogError::MissingBlock)?;
            if owner != &tab.session {
                return Err(CatalogError::WrongOwner);
            }
            Ok(())
        })
    }
}
