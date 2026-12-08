//! Selection, layout and ownership invariants shared by the host and clients.

use crate::layout::MAX_PANES_PER_WINDOW;
use crate::names::valid_tab_name;
use crate::window::selection::MAX_HOSTED_WINDOWS;
use crate::window::{WindowLayout, WindowView};
use crate::{BlockId, MAX_HOSTED_SESSIONS, SessionId, SessionView};
use std::collections::HashSet;
use std::hash::{BuildHasher, Hash};
use std::result;
use thiserror::Error;

/// A catalog or a command result violates a workspace invariant.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum CatalogError {
    /// A field is outside its domain.
    #[error("Invalid {0}")]
    Invalid(&'static str),
    /// An ID or a unique name appears twice.
    #[error("Duplicate {0}")]
    Duplicate(&'static str),
    /// A reference does not have a corresponding record.
    #[error("Missing {0}")]
    Missing(&'static str),
    /// A record count exceeds the host budget.
    #[error("Workspace exceeds host limits")]
    Limit,
    /// The tab still references a block outside the inventory.
    #[error("Tab refers to a missing block")]
    MissingBlock,
    /// Two placements refer to the same terminal.
    #[error("A pane belongs to two tabs")]
    MultipleOwners,
    /// The block and the tab belong to different sessions.
    #[error("Block and tab belong to different sessions")]
    WrongOwner,
    /// A receipt identifies a process from another host run.
    #[error("Terminal belongs to another runtime")]
    WrongRuntime,
    /// A placement receipt does not identify an owned terminal.
    #[error("Terminal is not in the confirmed tab")]
    Unplaced,
}

type Result<T> = result::Result<T, CatalogError>;

impl<T: Eq + Hash> WindowLayout<T> {
    /// Each pane has a unique slot in a complete layout.
    ///
    /// # Errors
    /// Reject an invalid name, duplicate members or invalid split or floating positions.
    pub fn validate(&self) -> Result<()> {
        if !valid_tab_name(&self.name) {
            return Err(CatalogError::Invalid("tab name"));
        }
        if self.blocks.is_empty() || self.blocks.len() > MAX_PANES_PER_WINDOW {
            return Err(CatalogError::Invalid("pane count"));
        }
        let mut seen = HashSet::with_capacity(self.blocks.len());
        if self.blocks.iter().any(|pane| !seen.insert(pane)) {
            return Err(CatalogError::Duplicate("pane in tab"));
        }
        if !self.tree.valid_for(self.blocks.len()) {
            return Err(CatalogError::Invalid("shared tab split layout"));
        }
        if !self.valid_floating() {
            return Err(CatalogError::Invalid("floating pane layout"));
        }
        Ok(())
    }
}

impl WindowView {
    /// Check one tab before a client applies it.
    ///
    /// # Errors
    /// Reject invalid terminal references or split and floating layouts.
    pub fn validate(&self) -> Result<()> {
        self.layout.validate()?;
        self.validate_focus()
    }

    fn validate_focus(&self) -> Result<()> {
        if self
            .focus
            .reconciled(&self.layout.blocks, &self.layout.floating, &[])
            == Some(self.focus)
        {
            Ok(())
        } else {
            Err(CatalogError::Invalid("window focus"))
        }
    }

    /// Check a command reply before merging its tabs into a catalog.
    ///
    /// # Errors
    /// Reject invalid tabs, repeated IDs, multiple owners of one pane or too many tabs.
    pub fn validate_set(tabs: &[Self]) -> Result<()> {
        check_windows(tabs, Self::validate_focus)
    }
}

/// Return the IDs in a valid session catalog.
///
/// # Errors
/// Reject excess entries, invalid names, or duplicate IDs.
pub fn validate_sessions<'a>(
    sessions: impl IntoIterator<Item = &'a SessionView>,
) -> Result<HashSet<SessionId>> {
    let mut ids = HashSet::new();
    for session in sessions {
        if ids.len() == MAX_HOSTED_SESSIONS {
            return Err(CatalogError::Limit);
        }
        if !SessionView::valid_name(&session.name) {
            return Err(CatalogError::Invalid("session name"));
        }
        if !ids.insert(session.id) {
            return Err(CatalogError::Duplicate("session"));
        }
    }
    Ok(ids)
}

fn check_windows<'a>(
    tabs: impl IntoIterator<Item = &'a WindowView>,
    links: impl Fn(&WindowView) -> Result<()>,
) -> Result<()> {
    let mut ids = HashSet::new();
    let mut placed = HashSet::new();
    for entry in tabs {
        if ids.len() == MAX_HOSTED_WINDOWS {
            return Err(CatalogError::Limit);
        }
        entry.layout.validate()?;
        if !ids.insert(&entry.id) {
            return Err(CatalogError::Duplicate("workspace tab ID"));
        }
        if entry
            .layout
            .blocks
            .iter()
            .any(|block| !placed.insert(block))
        {
            return Err(CatalogError::MultipleOwners);
        }
        links(entry)?;
    }
    Ok(())
}

/// Check the owner of each placement after validating the window set.
///
/// # Errors
/// Reject a missing session or a block that fails the caller's membership check.
pub fn validate_ownership<'a>(
    sessions: &HashSet<SessionId, impl BuildHasher>,
    tabs: impl IntoIterator<Item = &'a WindowView>,
    check_pane: impl Fn(&WindowView, &BlockId) -> Result<()>,
) -> Result<()> {
    check_windows(tabs, |tab| {
        if tab
            .session
            .as_ref()
            .is_some_and(|id| !sessions.contains(id))
        {
            return Err(CatalogError::Missing("tab session"));
        }
        for block in &tab.layout.blocks {
            check_pane(tab, block)?;
        }
        Ok(())
    })
}

/// Check links between tabs, sessions and panes, including closed resources.
///
/// # Errors
/// Reject invalid or duplicate records, missing sessions or panes, multiple
/// owners and sets over the host limits.
pub fn validate_windows<'a>(
    sessions: impl IntoIterator<Item = &'a SessionView>,
    tabs: impl IntoIterator<Item = &'a WindowView>,
    contains_block: impl Fn(&BlockId) -> bool,
) -> Result<()> {
    validate_ownership(&validate_sessions(sessions)?, tabs, |_, block| {
        if !contains_block(block) {
            return Err(CatalogError::MissingBlock);
        }
        Ok(())
    })
}

/// Check the active window and visible focus of each open session.
///
/// # Errors
/// Reject missing or repeated active windows and any hidden or missing selection.
pub fn validate_focus(windows: &[WindowView]) -> Result<()> {
    let mut active = HashSet::new();
    for entry in windows {
        entry.validate_focus()?;
        if entry.focus.is_active && !active.insert(entry.session) {
            return Err(CatalogError::Duplicate("active window"));
        }
    }
    if !windows
        .iter()
        .all(|window| active.contains(&window.session))
    {
        return Err(CatalogError::Missing("active window"));
    }
    Ok(())
}
