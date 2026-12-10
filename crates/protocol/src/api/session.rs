//! A collection of blocks and windows, including resources held for Undo.

use super::block::{LaunchOptions, Program, TerminalBinding};
use super::catalog::CatalogVersion;
use super::window::{SplitAxis, SplitRatio};
use crate::{BlockId, CloseId, SessionId, WindowId};
pub use kade_session::layout::navigation::{AtEdge, Cycle, Direction};
pub use kade_session::{MAX_HOSTED_SESSIONS, SessionScope, SessionView};
use serde::{Deserialize, Serialize};
use std::iter;

/// A session and its members at one host revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionInfo {
    /// Session identity.
    pub id: SessionId,
    /// Display name.
    pub name: String,
    /// Selected window, if any.
    pub active_window: Option<WindowId>,
    /// Windows in the server's display order.
    pub windows: Vec<WindowId>,
    /// Placed and detached resources.
    pub blocks: Vec<BlockId>,
}

/// Start a window of terminals.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum InitialWindow {
    /// Start one terminal in the entire window.
    Terminal {
        /// Client-generated window ID. Omit to allocate one on the host.
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<WindowId>,
        /// Initial window name. Omit for an automatic name.
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Absolute working directory on the host.
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        /// Program and arguments. Omit to start the default shell.
        #[serde(skip_serializing_if = "Option::is_none")]
        argv: Option<Program>,
        /// Environment and presentation overrides.
        #[serde(default, skip_serializing_if = "LaunchOptions::is_empty")]
        options: LaunchOptions,
    },
    /// Start one terminal for each pane in a tiled layout.
    Layout {
        /// Client-generated window ID. Omit to allocate one on the host.
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<WindowId>,
        /// Initial window name. Omit for an automatic name.
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Initial layout of the window.
        layout: InitialLayout,
    },
}

impl InitialWindow {
    /// The requested window ID, if supplied.
    #[must_use]
    pub const fn id(&self) -> Option<WindowId> {
        match self {
            Self::Terminal { id, .. } | Self::Layout { id, .. } => *id,
        }
    }

    /// Number of terminals to start in the window.
    #[must_use]
    pub fn pane_count(&self) -> usize {
        match self {
            Self::Terminal { .. } => 1,
            Self::Layout { layout, .. } => layout.pane_count(),
        }
    }
}

/// A terminal or a divider in an initial window.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InitialLayout {
    /// Start one terminal in this region.
    Pane(InitialPane),
    /// Divide this region between two subtrees.
    Split {
        /// Direction from the first child toward the second.
        axis: SplitAxis,
        /// Share of the first child, from 0.01 through 0.99.
        ratio: SplitRatio,
        /// Left or upper subtree.
        first: Box<Self>,
        /// Right or lower subtree.
        second: Box<Self>,
    },
}

impl InitialLayout {
    /// Number of terminals to start in the layout.
    #[must_use]
    pub fn pane_count(&self) -> usize {
        match self {
            Self::Pane(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }
}

/// Launch settings for one pane of an initial layout.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InitialPane {
    /// Absolute working directory on the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Program and arguments. Omit to start the default shell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argv: Option<Program>,
    /// Environment and presentation overrides.
    #[serde(default, skip_serializing_if = "LaunchOptions::is_empty")]
    pub options: LaunchOptions,
}

/// The session and initial terminal windows from one committed create.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCreateReceipt {
    /// Stable ID of the new session.
    pub id: SessionId,
    /// Session name at creation.
    pub name: String,
    /// Catalog version that first contains the session and windows.
    pub version: CatalogVersion,
    /// New windows in request order.
    pub initial_windows: Vec<InitialWindowReceipt>,
}

impl SessionCreateReceipt {
    /// Take the session ID and name from the receipt.
    #[must_use]
    pub fn into_session(self) -> SessionView {
        SessionView {
            id: self.id,
            name: self.name,
        }
    }
}

/// The window and terminal identities from one initial launch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InitialWindowReceipt {
    /// Stable window ID.
    pub window: WindowId,
    /// Exact address of the first terminal at creation.
    pub terminal: TerminalBinding,
    /// Exact addresses of the remaining terminals in layout order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_terminals: Vec<TerminalBinding>,
}

impl InitialWindowReceipt {
    /// Exact terminal addresses in layout order.
    pub fn terminals(&self) -> impl Iterator<Item = &TerminalBinding> {
        iter::once(&self.terminal).chain(&self.additional_terminals)
    }
}

/// What must still match when the host accepts a new session close.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionCloseGuard {
    /// Check the windows and resources of the reviewed session.
    #[default]
    Membership,
    /// Close the selected session even if its contents changed.
    Selection,
}

/// The exact session reservation created by one close.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SessionClose {
    /// ID of the session.
    pub id: SessionId,
    /// Client-generated close ID. Reuse it on retry.
    pub close: CloseId,
    /// Catalog version used to prepare the close. Reuse it on retry.
    pub at: CatalogVersion,
}

/// One session held for the caller's Undo.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ClosedSession {
    /// Session name and ID.
    pub session: SessionView,
    /// Target for Undo.
    pub selection: SessionClose,
}

/// A lookup in the caller's retained close history.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UndoSelector {
    /// The most recent retained close.
    Latest,
    /// A retained window close that contains this window.
    Window(WindowId),
}

/// A reservation selected by an authenticated lookup.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedClose {
    /// The commit that created the reservation.
    pub version: CatalogVersion,
    /// Return only this window in the receipt when the lookup selected a window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowId>,
}

/// The resource or group reserved by a close.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseTarget {
    /// Exact result of a close lookup, including the host run.
    Resolved(ResolvedClose),
    /// Exact session close, including the host run.
    Session(SessionClose),
    /// ID from a group close.
    Selection(CloseId),
    /// ID of one selection of blocks.
    Blocks(CloseId),
}

/// Retention interval in seconds when the host has no override.
pub const DEFAULT_UNDO_SECONDS: u16 = 60;
/// Largest close interval accepted by the host, in seconds.
pub const MAX_UNDO_SECONDS: u16 = 300;
