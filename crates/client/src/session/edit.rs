use crate::api::session_id;
use crate::host::Host;
use crate::{Error, Result};
use kade_protocol::api::request::{ApiRequest, SessionRequest};
use kade_protocol::api::session::SessionView;
use kade_protocol::{BootId, SessionId};
use std::sync::Arc;

/// One session change admitted by a live catalog. Clones share the same request identity.
#[derive(Clone)]
pub struct SessionEdit(Arc<Change>);

struct Change {
    epoch: BootId,
    id: SessionId,
    action: Action,
}

enum Action {
    Create(Option<String>),
    Rename(String),
}

impl SessionEdit {
    /// Allocate the identity before sending the request. The host can choose the name.
    #[must_use]
    pub fn create(epoch: BootId, name: Option<String>) -> Self {
        Self(Arc::new(Change {
            epoch,
            id: session_id(),
            action: Action::Create(name),
        }))
    }

    /// Rename a session without changing its identity.
    #[must_use]
    pub fn rename(epoch: BootId, id: SessionId, name: String) -> Self {
        Self(Arc::new(Change {
            epoch,
            id,
            action: Action::Rename(name),
        }))
    }

    /// Session identity to expect in the host reply.
    #[must_use]
    pub fn id(&self) -> SessionId {
        self.0.id
    }

    /// Only a create request opens a new workspace.
    #[must_use]
    pub fn creates_session(&self) -> bool {
        matches!(self.0.action, Action::Create(_))
    }

    /// Distinguish later requests for the same session.
    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Host {
    /// Save a session on the host run that accepted the change.
    ///
    /// # Errors
    /// Reject a restart or an unexpected session ID or name.
    pub fn save_session(&self, edit: &SessionEdit) -> Result<SessionView> {
        let Change { epoch, id, action } = edit.0.as_ref();
        let name = match action {
            Action::Create(name) => {
                let command = ApiRequest::Session(SessionRequest::Create {
                    id: *id,
                    name: name.clone(),
                    initial_windows: Vec::new(),
                });
                let receipt = self
                    .workspace_request_in_epoch(&command, Some(*epoch))?
                    .created_session()?;
                return Ok(receipt.into_session());
            }
            Action::Rename(name) => name,
        };
        let command = ApiRequest::Session(SessionRequest::Rename {
            id: *id,
            name: name.clone(),
        });
        let session: SessionView = self
            .workspace_request_in_epoch(&command, Some(*epoch))?
            .one(b't')?;
        if session.id != *id || session.name != *name || !SessionView::valid_name(&session.name) {
            return Err(Error::ReceiptTarget("session"));
        }
        Ok(session)
    }
}
