//! Host identity, diagnostics and waiting for a resource to finish.

use crate::api::catalog::CatalogVersion;
use crate::{BootId, ProcessRef, SessionId, WindowId};
use serde::{Deserialize, Serialize};

/// The resources visible to a caller at one server revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ServerStatus {
    /// Current revision, scoped to this server boot.
    pub version: CatalogVersion,
    /// Open sessions.
    pub sessions: usize,
    /// Visible windows.
    pub windows: usize,
    /// Open terminal blocks.
    pub terminals: usize,
    /// Available nonvisual blocks.
    pub services: usize,
}

/// Build information for diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct HostBuild {
    /// Package version of the running host.
    pub version: String,
    /// Source revision when supplied at build time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// Host metadata returned by discovery without changing workspace state.
#[derive(Debug, Deserialize, Serialize)]
pub struct ServerInfo {
    /// Wire version of the host.
    pub protocol: u16,
    /// Run identifier used to compare catalog revisions.
    pub epoch: BootId,
    /// Configured display label when available.
    pub host_name: Option<String>,
    /// Package version and optional source revision for diagnostics.
    pub host_build: HostBuild,
}

/// Maximum number of recent requests retained for diagnostics.
pub const REQUEST_LOG_LIMIT: usize = 64;

/// A diagnostic entry without command arguments or terminal content.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct RequestRecord {
    /// Time of the entry in whole seconds since the Unix epoch.
    pub unix_seconds: u64,
    /// Wire name from the workspace operation table.
    pub operation: String,
    /// Whether the host completed the request successfully.
    pub success: bool,
}

/// A terminal completes on process exit. A window or session completes on close, even if a client
/// later uses Undo.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WaitTarget {
    /// Return the exit status, including a retained job result.
    Terminal {
        /// Live or retained terminal process.
        terminal: ProcessRef,
    },
    /// Observe the first close of a visible window.
    Window {
        /// Stable catalog ID of the open window.
        id: WindowId,
    },
    /// Observe the first close of a group of windows.
    Session {
        /// ID of the open session.
        id: SessionId,
    },
}
