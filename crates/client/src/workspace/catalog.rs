//! Admit catalog changes on the run that supplied the selected resources.

use super::{Subscription, Workspace};
use crate::host::Host;
use crate::session::structure::Rejection;
use crate::session::{SessionEdit, ViewId};
use crate::{Error, Result};
use kade_protocol::api::request::{ApiRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::WindowView;
use kade_protocol::{BootId, SessionId, WindowId};
use std::collections::HashSet;
use std::sync::Arc;

/// The data required to create or rename a session.
#[derive(Clone, PartialEq, Eq)]
pub enum SessionSave {
    /// Use the supplied name or the host's default.
    Create(Option<String>),
    /// Replace the name of an existing session.
    Rename(SessionId, String),
}

/// A position beside an unselected tab in the same session as the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabPosition {
    /// Place the selection immediately before this tab.
    Before(WindowId),
    /// Place the selection immediately after this tab.
    After(WindowId),
}

/// A change whose confirmed result will arrive on the catalog stream.
pub struct CatalogEdit {
    pub(super) view: ViewId,
    epoch: BootId,
    command: Arc<ApiRequest>,
}

pub(super) struct Assignment {
    tab: WindowId,
    session: Option<SessionId>,
    request: Arc<ApiRequest>,
}

impl Workspace {
    /// Check whether the view can save this session on the selected host.
    ///
    /// # Errors
    /// Reject a different host, a missing live catalog, a pending session save,
    /// a closed rename target, or an invalid name.
    pub fn check_session_save(&self, host: &Host, save: &SessionSave) -> Result<(), Rejection> {
        self.check_host_binding(host)?;
        self.session_save_epoch(save).map(|_| ())
    }

    fn session_save_epoch(&self, save: &SessionSave) -> Result<BootId, Rejection> {
        let live = self.live().ok_or(Rejection::Disconnected)?;
        if self.pending_session.is_some() {
            return Err(Rejection::SessionSavePending);
        }

        let name = match save {
            SessionSave::Create(name) => name.as_deref(),
            SessionSave::Rename(id, name) => {
                if !live.sessions.iter().any(|session| session.id == *id) {
                    return Err(Rejection::SessionClosed);
                }
                Some(name.as_str())
            }
        };
        if name.is_some_and(|name| !SessionView::valid_name(name)) {
            return Err(Rejection::InvalidSessionName);
        }
        Ok(live.version.epoch)
    }

    /// Reserve the session identity before sending a create or rename request.
    pub(super) fn begin_session_save(
        &mut self,
        save: SessionSave,
    ) -> Result<SessionEdit, Rejection> {
        let epoch = self.session_save_epoch(&save)?;
        let edit = match save {
            SessionSave::Create(name) => SessionEdit::create(epoch, name),
            SessionSave::Rename(id, name) => SessionEdit::rename(epoch, id, name),
        };
        self.pending_session = Some(edit.clone());
        Ok(edit)
    }

    /// Return the change that can still affect this view.
    #[must_use]
    pub const fn pending_session(&self) -> Option<&SessionEdit> {
        self.pending_session.as_ref()
    }

    /// Accept a success or failure once, even if the catalog arrived first.
    #[must_use]
    pub fn finish_session_save(&mut self, edit: &SessionEdit) -> bool {
        self.pending_session
            .take_if(|pending| pending.matches(edit))
            .is_some()
    }

    /// Stop following the reply. The host may already have committed the change.
    pub fn cancel_session_save(&mut self) {
        self.pending_session = None;
    }

    fn edit(&self, command: ApiRequest) -> Result<CatalogEdit, Rejection> {
        let live = self.live().ok_or(Rejection::Disconnected)?;
        Ok(CatalogEdit {
            view: self.viewport.id,
            epoch: live.version.epoch,
            command: Arc::new(command),
        })
    }

    /// Change a tab title or restore its automatic title.
    ///
    /// # Errors
    /// Reject a disconnected view or a tab that no longer has an owner.
    pub fn tab_title(&self, id: WindowId, name: Option<String>) -> Result<CatalogEdit, Rejection> {
        if self.tab(id).is_none() {
            return Err(Rejection::TabChanged);
        }
        self.edit(ApiRequest::Window(WindowRequest::Rename { id, name }))
    }

    /// Move selected tabs in their current order within one session.
    /// Ungrouped tabs form one scope. Return no edit if the order already matches.
    ///
    /// # Errors
    /// Reject a disconnected view, an empty or repeated selection, or tabs
    /// that are missing, selected as the target, or in different sessions.
    pub fn move_tabs(
        &self,
        selection: Vec<WindowId>,
        position: TabPosition,
    ) -> Result<Option<CatalogEdit>, Rejection> {
        let Subscription::Live(host) = &self.subscription else {
            return Err(Rejection::Disconnected);
        };
        let (beside, offset) = match position {
            TabPosition::Before(tab) => (tab, 0),
            TabPosition::After(tab) => (tab, 1),
        };
        let target = host.tab(beside).ok_or(Rejection::TabChanged)?;
        let session = host.session(target.session).ok_or(Rejection::TabChanged)?;
        let selected: HashSet<_> = selection.iter().copied().collect();
        if selected.is_empty()
            || selected.len() != selection.len()
            || selected.contains(&beside)
            || selected.iter().any(|&id| session.window(id).is_none())
        {
            return Err(Rejection::TabChanged);
        }

        let tabs = session.windows();
        let index = tabs
            .iter()
            .position(|tab| tab.id == beside)
            .ok_or(Rejection::TabChanged)?;
        let (earlier, later) = tabs.split_at(index + offset);
        let is_selected = |tab: &&WindowView| selected.contains(&tab.id);
        let adjoining = earlier.iter().rev().take_while(is_selected).count()
            + later.iter().take_while(is_selected).count();
        if adjoining == selection.len() {
            return Ok(None);
        }

        let before = later.iter().find(|tab| !is_selected(tab)).map(|tab| tab.id);
        self.edit(ApiRequest::Window(WindowRequest::Move {
            selection,
            before,
        }))
        .map(Some)
    }

    /// Remove an empty session.
    ///
    /// # Errors
    /// Reject a disconnected view.
    pub fn delete_session(&self, id: SessionId) -> Result<CatalogEdit, Rejection> {
        self.edit(ApiRequest::Session(SessionRequest::Delete { id }))
    }

    /// Move a session before another session or to the end.
    ///
    /// # Errors
    /// Reject a disconnected view.
    pub fn order_session(
        &self,
        id: SessionId,
        before: Option<SessionId>,
    ) -> Result<CatalogEdit, Rejection> {
        self.edit(ApiRequest::Session(SessionRequest::Move { id, before }))
    }

    /// Assign selected tabs and follow the active tab only to the requested session.
    ///
    /// # Errors
    /// Reject a disconnected view or a session outside the live catalog.
    pub fn assign_tabs(
        &mut self,
        selection: Vec<WindowId>,
        session: Option<SessionId>,
        active: Option<WindowId>,
    ) -> Result<CatalogEdit, Rejection> {
        let live = self.live().ok_or(Rejection::Disconnected)?;
        if session.is_some_and(|id| !live.sessions.iter().any(|entry| entry.id == id)) {
            return Err(Rejection::SessionClosed);
        }
        let follow = active.filter(|tab| selection.contains(tab));
        let change = self.edit(ApiRequest::Window(WindowRequest::Transfer {
            selection,
            session,
        }))?;
        self.assignment = follow.map(|id| Assignment {
            tab: id,
            session,
            request: Arc::clone(&change.command),
        });
        Ok(change)
    }

    /// Follow only a matching transfer of the still active tab.
    pub fn take_session_change(&mut self, active: Option<WindowId>) -> bool {
        let Some(pending) = self.assignment.take() else {
            return false;
        };
        if Some(pending.tab) != active {
            return false;
        }
        let Some(tab) = self.tab(pending.tab) else {
            return false;
        };
        if tab.session == pending.session {
            return true;
        }
        self.assignment = Some(pending);
        false
    }

    /// Cancel the matching transfer and suppress errors from a previous run.
    pub fn reject_catalog_edit(&mut self, edit: &CatalogEdit) -> bool {
        if self
            .assignment
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.request, &edit.command))
        {
            self.assignment = None;
        }
        self.live()
            .is_some_and(|catalog| catalog.version.epoch == edit.epoch)
    }
}

impl Host {
    /// Send a catalog change and check the identities in the reply.
    ///
    /// # Errors
    /// Fail on restart, a rejected change, or a response for different resources.
    pub fn edit_catalog(&self, edit: &CatalogEdit) -> Result<()> {
        let tabs = self
            .workspace_request_in_epoch(&edit.command, Some(edit.epoch))?
            .tabs()?;
        edit.confirm(&tabs)
    }
}

impl CatalogEdit {
    /// Apply a scene's move request to its confirmed host order.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub fn simulate_move(&self, tabs: &mut Vec<WindowView>) -> bool {
        use kade_protocol::api::window::move_windows;

        let ApiRequest::Window(WindowRequest::Move { selection, before }) = self.command.as_ref()
        else {
            return false;
        };
        let selected: Vec<_> = tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| selection.contains(&tab.id).then_some(index))
            .collect();
        let destination = before.and_then(|id| tabs.iter().position(|tab| tab.id == id));
        selection.len() == selected.len()
            && before.is_some() == destination.is_some()
            && move_windows(tabs, &selected, destination).is_ok()
    }

    fn confirm(&self, tabs: &[WindowView]) -> Result<()> {
        let valid = match self.command.as_ref() {
            ApiRequest::Window(WindowRequest::Transfer { selection, session }) => {
                tabs.len() == selection.len()
                    && tabs
                        .iter()
                        .all(|entry| entry.session == *session && selection.contains(&entry.id))
            }
            _ => tabs.is_empty(),
        };
        valid
            .then_some(())
            .ok_or(Error::ReceiptTarget("catalog change"))
    }
}
