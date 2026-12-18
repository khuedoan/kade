use crate::session::store::WriterState;
use crate::session::{Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::SessionId;
use kade_protocol::api::session::SessionView;

impl Workspace {
    pub(super) fn session_entries(&self) -> impl Iterator<Item = &SessionView> {
        self.directory.sessions().chain(self.closed_sessions())
    }

    pub(super) fn check_new_session(&self, writer: &WriterState, id: SessionId) -> Result<()> {
        if self.directory.session(id).is_some()
            || writer.owns(id)
            || self.closed_sessions().any(|entry| entry.id == id)
        {
            return Err(Error::Conflict("Session ID is reserved"));
        }
        if !self
            .settings
            .max_sessions
            .allows(self.session_entries().count() + writer.creating(), 1)
        {
            return Err(Error::Limit("Session"));
        }
        Ok(())
    }

    pub(super) fn check_session_name(name: &str) -> Result<()> {
        if !SessionView::valid_name(name) {
            return Err(Error::Invalid("session name"));
        }
        Ok(())
    }

    pub(super) fn new_session(&self, id: SessionId, name: Option<String>) -> Result<SessionView> {
        let name = if let Some(name) = name {
            Self::check_session_name(&name)?;
            name
        } else {
            SessionView::generated_name(id, self.session_entries())
                .ok_or(Error::Conflict("No automatic session name is available"))?
        };
        Ok(SessionView { id, name })
    }

    pub(super) fn check_session(&self, id: Option<SessionId>) -> Result<()> {
        if let Some(id) = id
            && let Some(closed) = self.closed_sessions().find(|s| s.id == id)
        {
            return Err(Error::RestoreSession(closed.name.clone()));
        }

        if id.is_some_and(|id| self.directory.session(id).is_none()) {
            return Err(Error::Missing("session"));
        }
        Ok(())
    }
}

impl Sessions {
    pub(crate) fn list_sessions(&self, include_closed: bool) -> Vec<SessionView> {
        let state = self.read();
        if include_closed {
            state.session_entries().cloned().collect()
        } else {
            state.directory.sessions().cloned().collect()
        }
    }

    pub(crate) fn rename_session(&self, id: SessionId, name: String) -> Result<SessionView> {
        self.transact(|edit, _| edit.rename_session(id, name))
            .map(|commit| commit.value)
    }

    pub(crate) fn order_session(&self, id: SessionId, before: Option<SessionId>) -> Result<()> {
        self.transact(|edit, _| edit.order_session(id, before))
            .map(|commit| commit.value)
    }

    pub(crate) fn delete_session(&self, id: SessionId) -> Result<()> {
        self.transact(|edit, writer| {
            let state = edit.state();
            let session = state.directory.session(id).ok_or(Error::Missing("session"))?;
            if writer.owns(id)
                || state.blocks.services().any(|(_, service)| service.scope.id() == Some(id))
                || state.blocks.listed().any(|pane| pane.scope.id() == Some(id))
                || !session.windows().is_empty()
                || state.reserved_windows().any(|tab| tab.session == Some(id))
            {
                return Err(Error::Conflict(
                    "Move or close the session's blocks and wait for Undo to expire before deleting it",
                ));
            }

            edit.delete_session(id)
        }).map(|commit| commit.value)
    }
}
