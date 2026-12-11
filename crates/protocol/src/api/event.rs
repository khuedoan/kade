//! Workspace event records and their subscription scopes.

use super::activity::TerminalProgress;
use super::block::external::{ExternalFields, ExternalName};
use super::client::InteractionKind;
use crate::terminal::PaneController;
use crate::tunnel::Listener;
use crate::{BlockId, ProcessRef, RegistrationId, SessionId};
use serde::{Deserialize, Serialize};

/// A record on the workspace event stream.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum Event {
    /// A hosted session changed.
    Session(SessionEvent),
    /// A desktop command client connected or disconnected.
    Client(ClientEvent),
    /// A terminal or its placement changed.
    Pane(PaneEvent<PaneChange>),
    /// A desktop reported an interaction with a terminal.
    Interaction(PaneEvent<InteractionDetails>),
    /// An installed provider emitted a host-local record.
    Provider(ProviderEvent),
}

/// A change to a hosted session.
#[derive(Deserialize, Serialize)]
pub struct SessionEvent {
    /// Session that changed.
    pub session: SessionId,
    /// Session name after the change, or its last name on deletion.
    pub name: String,
    /// Change that occurred.
    #[serde(rename = "kind")]
    pub change: SessionChange,
}

/// Changes to the lifetime or name of a hosted session.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionChange {
    /// Added a session.
    #[serde(rename = "session_created")]
    Created,
    /// Changed the name.
    #[serde(rename = "session_renamed")]
    Renamed,
    /// Removed the session.
    #[serde(rename = "session_deleted")]
    Deleted,
    /// Closed the session with possible Undo.
    #[serde(rename = "session_closed")]
    Closed,
    /// Reopened the session through Undo.
    #[serde(rename = "session_restored")]
    Restored,
}

/// The source of events on one desktop control stream.
#[derive(Clone, Deserialize, Serialize)]
pub struct ClientRegistration {
    /// Name used to route desktop commands.
    #[serde(rename = "client")]
    pub name: String,
    /// Host-assigned identity for this connection.
    #[serde(rename = "registration")]
    pub id: RegistrationId,
}

/// A change to a desktop command client registration.
#[derive(Deserialize, Serialize)]
pub struct ClientEvent {
    /// The registration that began or ended.
    #[serde(flatten)]
    pub source: ClientRegistration,
    /// Change that occurred.
    #[serde(rename = "kind")]
    pub change: ClientChange,
}

/// Changes to the lifetime of a desktop command client registration.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientChange {
    /// Registered a desktop.
    #[serde(rename = "client_connected")]
    Connected,
    /// Removed the desktop registration.
    #[serde(rename = "client_disconnected")]
    Disconnected,
}

/// A record about an exact terminal process.
#[derive(Deserialize, Serialize)]
pub struct PaneEvent<T> {
    /// Terminal name.
    pub pane: String,
    /// Live process identity.
    pub process: ProcessRef,
    /// Current owner, if the terminal belongs to a named session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Change or interaction details.
    #[serde(flatten)]
    pub details: T,
}

/// An interaction reported by a registered desktop.
#[derive(Deserialize, Serialize)]
pub struct InteractionDetails {
    /// The desktop that reported the action.
    #[serde(flatten)]
    pub source: ClientRegistration,
    /// Action without clipboard contents or terminal text.
    pub kind: InteractionKind,
}

/// Changes to a terminal or its placement.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PaneChange {
    /// Started a process.
    PaneCreated,
    /// Closed a pane.
    #[serde(rename = "pane_closed")]
    Closed,
    /// Restored the pane through Undo.
    #[serde(rename = "pane_restored")]
    Restored,
    /// Moved the pane between sessions or the ungrouped workspace.
    #[serde(rename = "pane_transferred")]
    Transferred {
        /// Owner before the transfer.
        previous_session: Option<SessionId>,
    },
    /// Focused a terminal attachment.
    PaneFocused {
        /// Attachment ID.
        attachment: u64,
    },
    /// Changed the terminal controller.
    OwnerChanged {
        /// Current controller, if one exists.
        controller: Option<PaneController>,
    },
    /// Changed the terminal size.
    PaneResized {
        /// Vertical cell count.
        rows: u16,
        /// Horizontal cell count.
        cols: u16,
    },
    /// The terminal rang its bell.
    Bell,
    /// Changed the terminal title.
    TitleChanged {
        /// Title from the terminal.
        title: String,
    },
    /// Changed the working directory.
    PwdChanged {
        /// Working directory from the terminal.
        pwd: String,
    },
    /// Changed the progress indicator.
    ProgressChanged {
        /// Current progress, if set.
        progress: Option<TerminalProgress>,
    },
    /// The child process exited.
    ChildExit {
        /// Exit status.
        code: u32,
    },
    /// A port watch found a different set of listeners.
    PortsChanged {
        /// Current listeners.
        ports: Vec<Listener>,
    },
}

/// A custom event declared and emitted by an installed executable provider.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename = "provider_event")]
pub struct ProviderEvent {
    /// Service block that emitted the event.
    pub block: BlockId,
    /// Session that owns the block when the host publishes the event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Installed provider that owns the event schema.
    pub provider: ExternalName,
    /// Event name in the provider manifest.
    pub name: ExternalName,
    /// Fields declared in the event schema.
    pub payload: ExternalFields,
}

/// Select workspace event records after stream admission.
#[derive(Clone, Copy)]
pub enum EventFilter {
    /// Follow the lifetime and names of hosted sessions.
    Host,
    /// Follow changes to this session, including changes to its blocks.
    Session(SessionId),
    /// Follow every event admitted to the stream.
    All,
}

impl EventFilter {
    /// Decide whether a known event matches this filter.
    #[must_use]
    pub fn includes(self, event: &Event) -> bool {
        match self {
            Self::Host => matches!(event, Event::Session(_)),
            Self::All => true,
            Self::Session(id) => match event {
                Event::Session(event) => event.session == id,
                Event::Client(_) => false,
                Event::Pane(event) => {
                    event.session == Some(id)
                        || matches!(
                            event.details,
                            PaneChange::Transferred { previous_session } if previous_session == Some(id)
                        )
                }
                Event::Interaction(event) => event.session == Some(id),
                Event::Provider(event) => event.session == Some(id),
            },
        }
    }

    /// Filter a record whose kind or details require a newer client.
    #[must_use]
    pub fn includes_unknown(
        self,
        session: Option<SessionId>,
        previous_session: Option<SessionId>,
    ) -> bool {
        match self {
            Self::Host => false,
            Self::Session(id) => [session, previous_session].contains(&Some(id)),
            Self::All => true,
        }
    }
}
