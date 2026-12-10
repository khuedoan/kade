//! Block identity, provider capabilities and placement on a single server.

use crate::api::window::{FloatingBounds, PanePercent, SplitAnchor, SplitDirection, WindowView};
use crate::names::Candidate;
use crate::terminal::KeyEvent;
use crate::{BlockId, BootId, ProcessRef, SessionId, WindowId};
use kade_session::RegisteredTerminal;
pub use kade_session::TerminalBinding;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::num::NonZeroU16;
use strum::{EnumString, VariantNames};

pub mod external;
mod program;
pub mod service;

use external::{ExternalEventSchemas, ExternalFields, ExternalMethods, ExternalName};
pub use program::{Program, ProgramError};

/// Maximum live services, including those held for Undo.
pub const MAX_SERVICES: usize = 128;

/// A live terminal and the window that must still contain it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlacedPane {
    /// Expected window.
    pub window: WindowId,
    /// Exact terminal process, including its host run.
    pub process: ProcessRef,
}

/// Resource types a client can attach to from the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    /// A shell or a foreground job with a terminal stream.
    Terminal,
    /// A host directory.
    Filesystem,
    /// A fixed connection destination on the host.
    DialTunnel,
    /// A host listener.
    ListenTunnel,
    /// A host-installed, named executable provider.
    External,
}

impl BlockKind {
    /// The provider name used by the CLI.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Filesystem => "filesystem",
            Self::DialTunnel => "dial-tunnel",
            Self::ListenTunnel => "listen-tunnel",
            Self::External => "external",
        }
    }
}

/// A provider has a presentation only if it can be placed in a window.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockUiKind {
    /// A terminal grid with input, scrollback and selection.
    Terminal,
}

/// Operations implemented by an installed provider.
#[derive(Serialize)]
pub struct BlockProvider<'a> {
    /// Stable provider ID.
    pub kind: BlockKind,
    /// Graphical view, if any.
    pub ui: Option<BlockUiKind>,
    /// Methods that return one finite reply.
    pub methods: Cow<'a, [&'a str]>,
    /// Data streams that a client may open.
    pub streams: &'a [&'a str],
    /// Installed name for an executable provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'a ExternalName>,
    /// Argument and result fields for each executable method.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method_schemas: Option<&'a ExternalMethods>,
    /// Event fields for each declared executable provider event.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_schemas: Option<&'a ExternalEventSchemas>,
}

/// Parameters of a server-owned service. A service cannot be a terminal.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ServiceSpec<BindPort = NonZeroU16> {
    /// A directory on the host.
    Filesystem {
        /// Absolute directory path.
        root: String,
    },
    /// Connect each new stream to a fixed host loopback port.
    DialTunnel {
        /// Destination port.
        port: NonZeroU16,
    },
    /// Accept connections from the host loopback interface.
    ListenTunnel {
        /// A local request may leave this unset. An open listener always has a port.
        port: BindPort,
    },
    /// A named service installed by the host operator.
    External {
        /// The installed provider name.
        name: ExternalName,
    },
}

/// A service remains available without a window or terminal process.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceView {
    /// A persistent identity for the resource lifetime.
    pub block_id: BlockId,
    /// Current session, if assigned.
    pub session: Option<SessionId>,
    /// Fixed parameters for each method or stream.
    pub provider: ServiceSpec,
}

/// The position of a visible block. A detached block has no location.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct BlockLocation {
    /// Host window identity.
    pub window: WindowId,
    /// Zero for the tiled layout, then floating layers from back to front.
    pub layer: usize,
    /// Zero-based position in the window.
    pub index: usize,
    /// The window routes focus to this block.
    pub focused: bool,
    /// The block fills the window.
    pub zoomed: bool,
}

impl BlockLocation {
    /// Locate a block without resolving any display names.
    #[must_use]
    pub fn find(window: &WindowView, block: BlockId) -> Option<Self> {
        let index = window.layout.blocks.iter().position(|&id| id == block)?;
        Self::at(window, index)
    }

    /// Resolve a known layout position without searching for the block a second time.
    #[must_use]
    pub fn at(window: &WindowView, index: usize) -> Option<Self> {
        let block = *window.layout.blocks.get(index)?;
        let slot = u8::try_from(index).ok()?;
        let layer = window
            .layout
            .floating
            .iter()
            .position(|group| group.contains(slot))
            .map_or(0, |i| i + 1);
        Some(Self {
            window: window.id,
            layer,
            index,
            focused: window.focus.focused_block_id == block,
            zoomed: window.focus.zoomed_block_id == Some(block),
        })
    }
}

/// A resource and its current placement. Terminal and service data cannot overlap.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct BlockDescriptor {
    /// Stable identity, independent of placement.
    pub block: BlockId,
    /// Owning session.
    pub session: Option<SessionId>,
    /// Provider-specific state.
    #[serde(flatten)]
    pub metadata: BlockMetadata,
}

/// Information needed to open the provider.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BlockMetadata {
    /// A shell or job. A detached terminal has no location.
    Terminal {
        /// Terminal handle.
        name: String,
        /// User-supplied label.
        label: Option<String>,
        /// Live process identity.
        process: ProcessRef,
        /// Placement in the host layout.
        location: Option<BlockLocation>,
    },
    /// The parameters of a service.
    #[serde(untagged)]
    Service(ServiceSpec),
}

impl BlockDescriptor {
    /// Describe an existing terminal in the current server epoch.
    #[must_use]
    pub fn terminal(
        terminal: &TerminalResource,
        process: ProcessRef,
        location: Option<BlockLocation>,
    ) -> Self {
        Self {
            block: terminal.block_id,
            session: terminal.session,
            metadata: BlockMetadata::Terminal {
                name: terminal.name.clone(),
                label: terminal.label.clone(),
                process,
                location,
            },
        }
    }
}

impl From<ServiceView> for BlockDescriptor {
    fn from(view: ServiceView) -> Self {
        Self {
            block: view.block_id,
            session: view.session,
            metadata: BlockMetadata::Service(view.provider),
        }
    }
}

/// One input operation on a running terminal block.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockEvent {
    /// Send literal UTF-8 with no implicit line ending.
    Text(String),
    /// Encode a key event using the live terminal modes.
    Key(KeyEvent),
}

/// A provider method has exactly one reply.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Deserialize, Serialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum BlockMethod {
    /// Read title, directory and exit status without opening a screen.
    Metadata,
    /// Inspect one path relative to the filesystem root.
    Stat {
        /// Relative path.
        path: String,
    },
    /// List a directory relative to the filesystem root.
    List {
        /// Relative directory path.
        path: String,
    },
    /// Read a tunnel's fixed loopback endpoint.
    Endpoint,
    /// Call a finite method on an installed executable provider.
    External {
        /// A method declared by the selected provider.
        name: ExternalName,
        /// The exact fields required by the method.
        args: ExternalFields,
    },
}

/// The server checks the selected stream against the resource type.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Deserialize, Serialize)]
#[serde(tag = "stream", rename_all = "snake_case", deny_unknown_fields)]
pub enum BlockStream {
    /// Return the visible terminal text.
    Screen,
    /// Read one bounded regular file.
    Read {
        /// Relative path.
        path: String,
    },
    /// Open one connection to the fixed endpoint.
    Connect,
    /// Accept one connection from a listener.
    Accept,
}

/// A terminal listed in the workspace, with an optional display label.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalResource {
    /// Persistent terminal identity. A new terminal can reuse the same layout name.
    pub block_id: BlockId,
    /// Owning session, including while this block has no tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// Running instance of this terminal in the current catalog epoch.
    pub process_id: kade_session::ProcessId,
    /// Terminal handle used by command and attach requests.
    pub name: String,
    /// Optional name for display without changing the terminal ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl<T> From<&RegisteredTerminal<T>> for TerminalResource {
    fn from(terminal: &RegisteredTerminal<T>) -> Self {
        let process = terminal.binding.process;
        Self {
            block_id: process.block,
            session: terminal.scope.id(),
            process_id: process.process,
            name: terminal.binding.name.clone(),
            label: terminal.label.clone(),
        }
    }
}

impl TerminalResource {
    /// Match a user-supplied selector without changing the process identity.
    #[must_use]
    pub fn candidate(&self) -> Candidate<'_, BlockId> {
        Candidate {
            id: self.block_id,
            handle: Some(&self.name),
            label: self.label.as_deref(),
        }
    }

    /// Address this instance on the host run that reported it.
    #[must_use]
    pub const fn process(&self, boot: BootId) -> ProcessRef {
        ProcessRef {
            boot,
            block: self.block_id,
            process: self.process_id,
        }
    }
}

/// A running process, including one held for Undo.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TerminalInfo {
    /// Terminal and process on this host run.
    pub terminal: TerminalBinding,
    /// Process ID assigned by the operating system.
    pub pid: u32,
    /// Number of viewers attached to this process.
    pub attachments: usize,
}

/// Extent of a formatted export from the active terminal.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureRange {
    /// Include all available scrollback.
    #[default]
    History,
    /// Include only the visible rows.
    Screen,
    /// Stop just before the cursor, including the last cell at a pending wrap.
    ToCursor {
        /// Start on the first visible row instead of the first retained row.
        screen_only: bool,
    },
}

/// Encoding of terminal output across the capture reply frames.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(EnumString, VariantNames, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[strum(serialize_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum CaptureFormat {
    /// Plain text, also used when the request omits the format.
    #[default]
    Text,
    /// Terminal text with VT escape sequences.
    Vt,
    /// Markup for display outside a terminal.
    Html,
}

/// Optional environment, label, focus and exit handling for a new terminal.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchOptions {
    /// Variables to set in the child process.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Initial display label in the host catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Select the new terminal. By default, only a new window becomes active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<bool>,
    /// Keep the pane after the program exits until the user presses Enter.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_open: bool,
}

impl LaunchOptions {
    pub(super) fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Split a live terminal in a tab.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PaneSplit {
    /// Tab ID from the host catalog.
    pub id: WindowId,
    /// Name for the new terminal.
    pub pane: String,
    /// A live pane or two live panes that identify a split in this tab.
    pub anchor: SplitAnchor<ProcessRef>,
    /// Where the new terminal docks.
    pub direction: SplitDirection,
    /// Give the new pane 1 through 99 percent. Omit to use the host split policy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<PanePercent>,
    /// Float the new pane at this rectangle until it docks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<FloatingBounds>,
}

/// Where to start a terminal.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PaneTarget {
    /// Start the first terminal in a window.
    NewWindow {
        /// New window ID of 32 lowercase hexadecimal digits.
        id: WindowId,
        /// ID of the session to join, if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
        /// Terminal in the same session to supply the working directory.
        #[serde(skip_serializing_if = "Option::is_none")]
        inherit_from: Option<ProcessRef>,
    },
    /// Add a terminal to an existing window.
    Split(PaneSplit),
}
