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
    FileWindow, FloatingEdit, MoveDestination, MoveFocus, MoveSource, PanePlacement, SplitAxis,
    SplitResize, WindowCloseGuard, WindowLayout,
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
    /// Window layout, movement and selection.
    Window(WindowRequest) {
        /// Return the host layout and focus for one window.
        "window.inspect" => Inspect {
            /// Window identity.
            id: WindowId,
        },
        /// Move windows together in their current order.
        "window.move" => Move {
            /// Nonempty set of window IDs.
            #[cfg_attr(feature = "schema", schemars(length(max = MAX_HOSTED_WINDOWS)))]
            selection: Vec<WindowId>,
            /// Insert before an unselected window. Omit to append.
            #[serde(skip_serializing_if = "Option::is_none")]
            before: Option<WindowId>,
        },
        /// Transfer windows and their running blocks to another session.
        "window.transfer" => Transfer {
            /// Nonempty set of window IDs.
            #[cfg_attr(feature = "schema", schemars(length(max = MAX_HOSTED_WINDOWS)))]
            selection: Vec<WindowId>,
            /// Destination session. Omit to remove the windows from their session.
            #[serde(skip_serializing_if = "Option::is_none")]
            session: Option<SessionId>,
        },
        /// Close a set of windows with one Undo entry.
        "window.close" => Close {
            /// Nonempty set of window IDs.
            #[cfg_attr(feature = "schema", schemars(length(max = MAX_HOSTED_WINDOWS)))]
            selection: Vec<WindowId>,
            /// Require the selected IDs, the exact catalog or the reviewed tab contents.
            #[serde(default)]
            guard: WindowCloseGuard,
            /// Client history on the authenticated device. CLI calls share one history.
            #[serde(skip_serializing_if = "Option::is_none")]
            client: Option<kade_session::ClientId>,
            /// Client-generated identity for this entry.
            close: CloseId,
            /// Catalog version used to prepare this close. Keep it on retry.
            at: CatalogVersion,
        },
        /// Put a layout of existing terminals under host management.
        "window.create" => Create {
            /// Client-generated ID of 32 lowercase hexadecimal digits. Reuse it on retry.
            id: WindowId,
            /// Resolve every terminal in the same edit that adopts the layout.
            layout: WindowLayout<ProcessRef>,
            /// Insert before this tab ID, or append when absent.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            before: Option<WindowId>,
        },
        /// Start a window and its complete terminal layout in one revision.
        "window.build" => Build {
            /// Client key. Reuse it with the same arguments after a lost reply.
            request_id: RequestId,
            /// Owning session ID, or null for the ungrouped workspace.
            session: SessionScope,
            /// A terminal in this session to supply the default working directory.
            #[serde(skip_serializing_if = "Option::is_none")]
            inherit_from: Option<ProcessRef>,
            /// Window name, identity and terminal layout to start.
            window: InitialWindow,
        },
        /// Start a complete terminal layout beside a pane or group in one revision.
        "window.split" => Split {
            /// Client key. Reuse it with the same arguments after a lost reply.
            request_id: RequestId,
            /// Existing window, live anchor, and placement of the new layout.
            target: PaneSplit,
            /// Layout to start on the selected side of the anchor.
            layout: InitialLayout,
        },
        /// Start a shell or program with explicit placement options.
        "window.launch" => Launch {
            /// A fresh client key for this launch. Reuse it only for an exact retry.
            request_id: RequestId,
            /// Destination tab and optional split anchor.
            target: PaneTarget,
            /// Absolute host directory. Omit to use the launch default.
            cwd: Option<String>,
            /// Program and arguments. Omit for the default shell.
            argv: Option<Program>,
            /// Environment and presentation overrides.
            #[serde(default, skip_serializing_if = "LaunchOptions::is_empty")]
            options: LaunchOptions,
        },
        /// Adjust pane sizes without replacing the split tree.
        "window.resize" => Resize {
            /// ID of the tab that owns the layout.
            id: WindowId,
            /// Absolute, relative, or balanced adjustment.
            resize: SplitResize,
        },
        /// Change a floating group and its docked representation together.
        "window.layer" => Layer {
            /// ID of the tab that owns the layout.
            id: WindowId,
            /// Operation on one group or all floating groups.
            edit: FloatingEdit,
        },
        /// Activate a window without changing its focused block or zoom.
        "window.focus" => Focus {
            /// Window to activate in its session.
            window: WindowId,
        },
        /// Move a running terminal within a tab and return the saved catalog version.
        "window.arrange" => Arrange {
            /// ID of the tab that owns the layout.
            id: WindowId,
            /// Terminal being dragged.
            pane: ProcessRef,
            /// Terminal under the drop position.
            target: ProcessRef,
            /// Edge of the target, or a swap within the same layer.
            placement: PanePlacement,
        },
        /// Update the file blocks of a window. Omit content to close its last file.
        "window.files" => Files {
            /// Target window.
            id: WindowId,
            /// Host epoch and previous file revision. Use zero for a new file layout.
            at: CatalogVersion,
            /// Complete mixed layout, without file bytes.
            content: Option<Box<FileWindow>>,
        },
        /// Replace the automatic or user-provided tab label.
        "window.rename" => Rename {
            /// Stable ID of the tab.
            id: WindowId,
            /// A display label, or no override to resume automatic titles.
            name: Option<String>,
        },
        /// Hide a selection of panes in one edit. Undo restores the surviving shells together.
        "window.close_blocks" => CloseBlocks {
            /// Client history on the authenticated device. Command line calls share one history.
            #[serde(skip_serializing_if = "Option::is_none")]
            client: Option<kade_session::ClientId>,
            /// ID of the window that must own the selected terminals.
            source: WindowId,
            /// Distinct terminals in this tab.
            terminals: Vec<ProcessRef>,
            /// Client-generated ID of 32 lowercase hexadecimal digits. Reuse it on retry.
            close: CloseId,
            /// Catalog version used to prepare this close. Keep it on retry.
            at: CatalogVersion,
        },
    }
    /// Block resources, placement and provider operations.
    Block(BlockRequest) {
        /// Return installed providers and their capabilities.
        "block.types" => Types,
        /// Return live blocks, including detached resources.
        "block.list" => List {
            /// Limit the result to one session.
            session: Option<SessionId>,
        },
        /// Inspect one current block by identity.
        "block.inspect" => Inspect {
            /// Stable block ID.
            block: BlockId,
        },
        /// Acquire a nonvisual resource, with optional session ownership.
        "block.create" => Create {
            /// Client key for an exact retry. The host allocates the block ID.
            request_id: RequestId,
            /// Optional owning session.
            session: Option<SessionId>,
            /// Provider and fixed resource parameters.
            provider: ServiceSpec<Option<NonZeroU16>>,
        },
        /// Transfer a nonvisual block or clear its owner.
        "block.assign" => Assign {
            /// Existing resource.
            block: BlockId,
            /// New owner. Omit to detach.
            session: Option<SessionId>,
        },
        /// Send one input event to the same running process.
        "block.event" => Event {
            /// Address returned by the launch or resolution request.
            process: ProcessRef,
            /// Literal text or a key and its modifiers.
            event: BlockEvent,
        },
        /// Call one method implemented by this provider.
        "block.method" => Method {
            /// Live block ID.
            block: BlockId,
            /// Operation and typed arguments.
            request: BlockMethod,
        },
        /// Open a provider data stream.
        "block.stream" => Stream {
            /// Live block ID.
            block: BlockId,
            /// Stream and typed arguments.
            request: BlockStream,
        },
        /// Override the label displayed for a terminal.
        "block.rename" => Rename {
            /// Target terminal.
            terminal: ProcessRef,
            /// Use the supplied label, or clear the override when absent.
            label: Option<String>,
        },
        /// Activate a window and select one of its visible blocks.
        "block.focus" => Focus {
            /// Window that must still contain the block.
            window: WindowId,
            /// Persistent block identity.
            block: BlockId,
        },
        /// Activate a window and show one of its visible blocks alone.
        "block.zoom" => Zoom {
            /// Window that must still contain the block.
            window: WindowId,
            /// Persistent block identity.
            block: BlockId,
        },
        /// Remove a terminal from its tab and keep it running in its session.
        "block.detach" => Detach {
            /// Persistent identity of the terminal.
            block: BlockId,
            /// Tab that must still own the placement.
            from: WindowId,
        },
        /// Place an unplaced terminal in a tab in the same session.
        "block.place" => Place {
            /// Persistent identity of the terminal.
            block: BlockId,
            /// Existing destination tab.
            to: WindowId,
            /// Axis for splitting the first pane.
            axis: SplitAxis,
        },
        /// Stop a detached terminal or close a service.
        "block.close" => Close {
            /// Persistent identity of the terminal.
            block: BlockId,
        },
        /// Place a running terminal in its session, including a detached terminal.
        "block.move" => Move {
            /// Reuse this ID only when retrying this move.
            request_id: RequestId,
            /// Terminal whose process must survive the move.
            pane: ProcessRef,
            /// Expected tab ID or null for a detached pane.
            from: MoveSource,
            /// Keep the destination selection or follow the focused pane by default.
            #[serde(default)]
            focus: MoveFocus,
            /// Split an existing tab or create a tab in the same session.
            to: MoveDestination,
        },
        /// Exchange two placed terminals in the same session.
        "block.swap" => Swap {
            /// Reuse this ID only for an exact retry.
            request_id: RequestId,
            /// Catalog version used to select both panes.
            at: CatalogVersion,
            /// One pane and its expected window.
            first: PlacedPane,
            /// The other pane and its expected window.
            second: PlacedPane,
        },
    }
    /// Connected clients, prompts and actions.
    Client(ClientRequest) {
        /// List desktops registered for client control.
        "client.list" => List,
        /// Register a desktop for client control.
        "client.subscribe" => Subscribe {
            /// Set the interaction reporting policy for this stream.
            subscription: ClientSubscription,
            /// Name to reserve for this connection. It must be unique among active desktops.
            client: String,
        },
        /// Wait for the first desktop response or a cancellation reason.
        "client.prompt" => Prompt {
            /// Limit the prompt to one desktop. Omit to ask all registered desktops.
            client: Option<String>,
            /// Question with its input constraints and timeout.
            prompt: prompt::ClientPrompt,
        },
        /// Ask one desktop to perform an action and acknowledge it.
        "client.action" => Action {
            /// Desktop name. Required when several desktops are registered.
            client: Option<String>,
            /// Action to validate in the selected window.
            request: ClientAction,
        },
        /// Find an exact retained close without restoring it.
        "client.resolve_undo" => ResolveUndo {
            /// Client history on the authenticated device. Command line calls share one history.
            #[serde(skip_serializing_if = "Option::is_none")]
            client: Option<kade_session::ClientId>,
            /// Pick the most recent close or find the close of a particular window.
            selector: UndoSelector,
        },
        /// Restore one exact close. Reuse the target on retry.
        "client.undo_close" => UndoClose {
            /// Client history on the authenticated device. Command line calls share one history.
            #[serde(skip_serializing_if = "Option::is_none")]
            client: Option<kade_session::ClientId>,
            /// A specific reservation on this host.
            target: CloseTarget,
        },
    }
    /// Terminal input, output and process control.
    Terminal(TerminalRequest) {
        /// Find TCP listeners associated with a live shell.
        "terminal.ports" => Ports {
            /// Visible terminal whose process tree to inspect.
            terminal: ProcessRef,
        },
        /// List running terminals, including processes held for Undo.
        "terminal.list" => List,
        /// Start a terminal without putting it in a tab.
        "terminal.run" => Run {
            /// A fresh client key for this launch. Reuse it only for an exact retry.
            request_id: RequestId,
            /// Owning session. Omit for an ungrouped terminal.
            #[serde(skip_serializing_if = "Option::is_none")]
            session: Option<SessionId>,
            /// Program and arguments. Omit to start an interactive shell.
            #[serde(skip_serializing_if = "Option::is_none")]
            argv: Option<Program>,
            /// Absolute working directory on the host.
            #[serde(skip_serializing_if = "Option::is_none")]
            cwd: Option<String>,
            /// Include the job exit status in the final frame.
            wait: bool,
            /// Environment and presentation overrides.
            #[serde(default, skip_serializing_if = "LaunchOptions::is_empty")]
            options: LaunchOptions,
        },
        /// Return the identity of a live terminal or retained job.
        "terminal.resolve" => Resolve {
            /// A handle, label, block ID or unique ID suffix.
            name: String,
        },
        /// Read terminal output, including retained job output when available.
        "terminal.capture" => Capture {
            /// Live or retained terminal process.
            terminal: ProcessRef,
            /// Output encoding. The default is plain text.
            #[serde(default)]
            format: CaptureFormat,
            /// Select the part of the buffer to export.
            #[serde(default)]
            range: CaptureRange,
        },
        /// Read the current controller and waiting attachments.
        "terminal.control" => Control {
            /// A visible terminal process.
            terminal: ProcessRef,
        },
    }
    /// File browsing and preview requests.
    Filesystem(FilesystemRequest) {
        /// Resolve path candidates from terminal output on the host.
        "filesystem.resolve" => Resolve {
            /// Use the working directory of this visible terminal.
            terminal: ProcessRef,
            /// Up to 128 candidates in display order.
            paths: Vec<String>,
            /// Zero-based index of the candidate under the pointer.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pointed: Option<usize>,
        },
        /// Subscribe to changes of absolute paths on one private stream.
        "filesystem.watch" => Watch,
        /// Read a bounded file as a byte count followed by chunks.
        "filesystem.preview" => Preview {
            /// Absolute host path of a regular file.
            path: String,
        },
        /// List Git worktrees for the active terminal on this host.
        "filesystem.worktrees" => Worktrees {
            /// A visible terminal whose working directory selects the repository.
            terminal: ProcessRef,
        },
        /// List a directory for the host file picker.
        "filesystem.list" => List {
            /// Absolute host path, `~`, or a path below `~/`.
            path: String,
            /// Include regular files in the same listing budget as directories.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            include_files: bool,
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

impl BlockRequest {
    /// Select a visible block and set its zoom in one revision.
    #[must_use]
    pub const fn select(window: WindowId, block: BlockId, zoomed: bool) -> Self {
        if zoomed {
            Self::Zoom { window, block }
        } else {
            Self::Focus { window, block }
        }
    }
}
