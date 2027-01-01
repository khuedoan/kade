//! Workspace state at one server revision.

mod stream;

use crate::api::block::{ServiceView, TerminalBinding, TerminalResource};
use crate::api::server::HostBuild;
use crate::api::session::SessionView;
use crate::api::window::{SplitPolicy, WindowView};
use kade_session::{BlockId, BootId, CloseId};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
pub use stream::CatalogDecoder;

/// Visible workspace resources at one host revision.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Catalog {
    /// Wire version of the host.
    pub protocol: u16,
    /// A revision is meaningful only within its host run.
    #[serde(flatten)]
    pub version: CatalogVersion,

    /// Complete layouts for tabs with file blocks, including file-only tabs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_windows: Vec<super::window::FileWindow>,
    /// Visible terminals in host order.
    pub terminals: Vec<TerminalResource>,
    /// Resources that run independently of window placement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceView>,
    /// Most recent request for a pane that is still visible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<FocusRequest>,

    /// Version details for diagnostics.
    pub host_build: HostBuild,
    /// Split rule for tabs.
    pub split_policy: SplitPolicy,
    /// Restore interval in seconds. Zero disables Undo.
    pub undo_seconds: u16,
    /// Host label for the workspace selector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
    /// Sessions in host order.
    pub sessions: Vec<SessionView>,
}

/// A commit position within one run of the host.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CatalogVersion {
    /// Host run that accepted the operation.
    pub epoch: BootId,
    /// First revision that includes the result.
    pub revision: u64,
}

impl CatalogVersion {
    /// Return true after this subscription reaches the commit in the same host epoch.
    #[must_use]
    pub fn observes(&self, committed: &Self) -> bool {
        self.epoch == committed.epoch && self.revision >= committed.revision
    }
}

/// A committed close, with the Undo deadline for this request attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct CloseReceipt {
    /// Identity of the close operation.
    pub close: CloseId,
    /// First catalog revision that contains the close.
    pub version: CatalogVersion,
    /// Whole milliseconds from the host's start of this attempt to expiry.
    /// None if the original close has no live Undo reservation.
    pub undo_before_ms: Option<NonZeroU64>,
}

/// A single Undo commit. An empty session has no windows.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct RestoreReceipt {
    /// First catalog revision that contains this restore.
    pub version: CatalogVersion,
    /// Surviving windows in host order.
    pub windows: Vec<WindowView>,
}

/// The destination, process and revision confirmed by a launch or a move.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PlacementReceipt {
    /// Full tab after placement.
    #[serde(flatten)]
    pub destination: WindowView,
    /// Position the catalog must reach before the client can discard the receipt.
    pub version: CatalogVersion,
    /// The terminal placed in this tab.
    pub terminal: TerminalBinding,
}

/// A request to focus a pane when the client sees the corresponding revision.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FocusRequest {
    /// Stable identity of the block to show.
    pub block_id: BlockId,
    /// Revision at which the request was made. Later snapshots can repeat it.
    pub revision: u64,
}

/// A complete workspace at one host revision.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    /// Terminal inventory, settings and sessions.
    #[serde(flatten)]
    pub catalog: Catalog,
    /// Tabs in host order.
    pub windows: Vec<WindowView>,
}

impl Catalog {
    /// Look up a placed or detached terminal by its persistent block ID.
    #[must_use]
    pub fn terminal(&self, id: BlockId) -> Option<&TerminalResource> {
        self.terminals.iter().find(|pane| pane.block_id == id)
    }

    /// Resolve a terminal on this exact host run without opening a viewer.
    #[must_use]
    pub fn process(&self, name: &str) -> Option<kade_session::ProcessRef> {
        let pane = self.terminals.iter().find(|pane| pane.name == name)?;
        Some(pane.process(self.version.epoch))
    }

    /// Only a continuous subscription observes new requests. Never act on
    /// focus history delivered with the first snapshot after reconnecting.
    #[must_use]
    pub fn focus_since(&self, previous: Option<&CatalogVersion>) -> Option<BlockId> {
        let previous = previous?;
        let request = self.focus.as_ref()?;
        self.terminal(request.block_id)?;
        (previous.epoch == self.version.epoch
            && previous.revision < request.revision
            && request.revision <= self.version.revision)
            .then_some(request.block_id)
    }
}
