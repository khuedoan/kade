//! Workspace requests carry a resource and method in the op field.

mod diagnostic;

pub use diagnostic::RequestError;

use super::catalog::CatalogVersion;
use crate::api::block::{
    BlockEvent, BlockMethod, BlockStream, CaptureFormat, CaptureRange, LaunchOptions, PaneSplit,
    PaneTarget, PlacedPane, Program, ServiceSpec,
};
use crate::api::client::{ClientAction, ClientSubscription, prompt};
use crate::api::server::WaitTarget;
use crate::api::session::{
    CloseTarget, Direction, InitialLayout, InitialWindow, SessionClose, SessionCloseGuard,
    SessionScope, UndoSelector,
};
#[cfg(feature = "schema")]
use crate::api::window::MAX_HOSTED_WINDOWS;
use crate::api::window::{
    FloatingEdit, MoveDestination, MoveFocus, MoveSource, PanePlacement, SplitAxis, SplitResize,
    WindowCloseGuard, WindowLayout,
};
use crate::{CloseId, ProcessRef, RequestId, SessionId, WindowId};
use kade_session::BlockId;
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::num::NonZeroU16;

macro_rules! requests {
    ($($(#[$group_doc:meta])* $group:ident($ty:ident) {
        $($(#[$doc:meta])* $method:literal => $variant:ident $({ $($fields:tt)* })?,)*
    })*) => {
        /// A request to one resource. Its method identifies the resource on the wire.
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[derive(Serialize)]
        #[serde(untagged)]
        pub enum ApiRequest {
            $(
                $(#[$group_doc])*
                $group($ty),
            )*
        }

        $(
            $(#[$group_doc])*
            #[cfg_attr(feature = "schema", derive(schemars::JsonSchema), schemars(inline))]
            #[derive(Deserialize, Serialize)]
            #[serde(tag = "op", deny_unknown_fields)]
            pub enum $ty {
                $(
                    $(#[$doc])*
                    #[serde(rename = $method)]
                    $variant $({ $($fields)* })?,
                )*
            }
        )*

        impl<'de> Deserialize<'de> for ApiRequest {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct CommandObject;

                impl<'de> Visitor<'de> for CommandObject {
                    type Value = ApiRequest;

                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str("a workspace command object")
                    }

                    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<ApiRequest, M::Error> {
                        #[derive(Deserialize)]
                        #[serde(remote = "ApiRequest", untagged)]
                        enum Command {
                            $($group($ty),)*
                        }

                        Command::deserialize(MapAccessDeserializer::new(map))
                    }
                }

                deserializer.deserialize_map(CommandObject)
            }
        }

        impl ApiRequest {
            /// Wire names in discovery order.
            pub const METHODS: &'static [&'static str] = &[$($($method,)*)*];

            fn diagnose_fields(
                operation: &str,
                value: serde_value::Value,
            ) -> Option<serde_value::DeserializerError> {
                match operation {
                    $($($method)|* => $ty::deserialize(value).err(),)*
                    _ => None,
                }
            }

            /// The wire name without any request data.
            #[must_use]
            pub const fn method(&self) -> &'static str {
                match self {
                    $($(Self::$group($ty::$variant { .. }) => $method,)*)*
                }
            }
        }
    };
}

requests! {
    /// Host status, discovery and subscriptions.
    Server(ServerRequest) {
        /// Return host identity and the protocol version without changing the workspace.
        "server.info" => Info,
        /// Read recent command outcomes without their arguments.
        "server.logs" => Logs,
        /// Current resource counts and catalog revision.
        "server.status" => Status,
        /// Stream host events and optionally monitor one terminal's listeners.
        "server.events" => Events {
            /// Resolve once when this subscription starts.
            ports: Option<ProcessRef>,
        },
        /// Wait for process exit or a workspace close event.
        "server.wait" => Wait {
            /// Resolve this resource when the host starts the wait.
            target: WaitTarget,
            /// Time limit in milliseconds. Omit to wait indefinitely.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            timeout_ms: Option<u64>,
        },
    }
    /// Session membership, order and lifecycle.
    Session(SessionRequest) {
        /// Return a session with its current selection and members.
        "session.inspect" => Inspect {
            /// Session identity.
            id: SessionId,
        },
        /// Select a neighboring pane by position in the active window.
        "session.focus_direction" => FocusDirection {
            /// Session ID, or null to navigate ungrouped windows.
            #[serde(rename = "id")]
            scope: SessionScope,
            /// Spatial direction relative to the focused pane.
            direction: Direction,
            /// Continue at the opposite edge. The default is to stop.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            wrap: bool,
        },
        /// Select the next visible pane in the active window.
        "session.focus_next_pane" => FocusNextPane {
            /// Session ID, or null to navigate ungrouped windows.
            #[serde(rename = "id")]
            scope: SessionScope,
            /// Continue at the opposite edge. The default is to stop.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            wrap: bool,
        },
        /// Select the previous visible pane in the active window.
        "session.focus_previous_pane" => FocusPreviousPane {
            /// Session ID, or null to navigate ungrouped windows.
            #[serde(rename = "id")]
            scope: SessionScope,
            /// Continue at the opposite edge. The default is to stop.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            wrap: bool,
        },
        /// Activate the next window and keep its selection.
        "session.focus_next_window" => FocusNextWindow {
            /// Session ID, or null to navigate ungrouped windows.
            #[serde(rename = "id")]
            scope: SessionScope,
            /// Continue at the opposite edge. The default is to stop.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            wrap: bool,
        },
        /// Activate the previous window and keep its selection.
        "session.focus_previous_window" => FocusPreviousWindow {
            /// Session ID, or null to navigate ungrouped windows.
            #[serde(rename = "id")]
            scope: SessionScope,
            /// Continue at the opposite edge. The default is to stop.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            wrap: bool,
        },
        /// Read the open session groups in host order.
        "session.list" => List {
            /// Also list sessions retained for Undo.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            include_closed: bool,
        },
        /// Read sessions that this caller can restore.
        "session.closed" => Closed {
            /// Client history on the authenticated device. Command line calls share one history.
            #[serde(skip_serializing_if = "Option::is_none")]
            client: Option<kade_session::ClientId>,
        },
        /// Create a session and its initial terminal windows in one revision.
        "session.create" => Create {
            /// Client-generated ID of 32 lowercase hexadecimal digits. Retry with the same ID and arguments.
            id: SessionId,
            /// Requested label. Omit to generate a unique name.
            name: Option<String>,
            /// Ordered windows to start. Omit to create an empty session.
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            #[cfg_attr(feature = "schema", schemars(length(max = MAX_HOSTED_WINDOWS)))]
            initial_windows: Vec<InitialWindow>,
        },
        /// Change a session label without changing tab membership.
        "session.rename" => Rename {
            /// Stable ID of the open session.
            id: SessionId,
            /// New display label.
            name: String,
        },
        /// Remove an empty session with no tabs or panes reserved for Undo.
        "session.delete" => Delete {
            /// Stable ID of the open session.
            id: SessionId,
        },
        /// Hide the entire group and retain its tabs for Undo.
        "session.close" => Close {
            /// What must still match in the selected session. Keep it on retry.
            #[serde(default)]
            guard: SessionCloseGuard,
            /// Client history on the authenticated device. Command line calls share one history.
            #[serde(skip_serializing_if = "Option::is_none")]
            client: Option<kade_session::ClientId>,
            /// ID of the open session.
            id: SessionId,
            /// Client-generated ID of 32 lowercase hexadecimal digits. Reuse it on retry.
            close: CloseId,
            /// Current catalog version used to prepare this close. Keep it on retry.
            at: CatalogVersion,
        },
        /// Change session order without moving tabs between groups.
        "session.move" => Move {
            /// Session ID to move.
            id: SessionId,
            /// Insert before this session ID, or append when absent.
            before: Option<SessionId>,
        },
    }
}

impl SessionRequest {
    /// Submit one session close in the caller's Undo history.
    #[must_use]
    pub const fn close(selection: SessionClose, client: Option<kade_session::ClientId>) -> Self {
        Self::close_with_guard(selection, client, SessionCloseGuard::Membership)
    }

    /// Submit one session close with an explicit admission guard.
    #[must_use]
    pub const fn close_with_guard(
        selection: SessionClose,
        client: Option<kade_session::ClientId>,
        guard: SessionCloseGuard,
    ) -> Self {
        let SessionClose { id, close, at } = selection;
        Self::Close {
            guard,
            client,
            id,
            close,
            at,
        }
    }
}
