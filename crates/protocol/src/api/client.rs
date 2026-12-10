//! Control requests and optional interaction reports on the desktop subscription.

pub mod prompt;

use crate::WindowId;
use kade_session::{BlockId, ProcessRef};
use serde::{Deserialize, Serialize};

/// Tag for both the empty host poll and the desktop response with a JSON array.
pub const INTERACTION_POLL: u8 = b'I';
/// Maximum number of events the host accepts in one poll response.
pub const INTERACTION_BATCH: usize = 16;

/// A desktop event without terminal text, pointer coordinates, or clipboard data.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Interaction {
    /// Terminal name shown at the time of the action.
    pub pane: String,
    /// Process shown in the pane when the user acted.
    pub process: ProcessRef,
    /// Action to report to workspace event subscribers.
    pub kind: InteractionKind,
}

/// Actions available when the desktop enables interaction reports.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionKind {
    /// A pointer press inside a terminal.
    Click,
    /// Completion of a text selection, independent of automatic copy.
    Selection,
    /// Transfer of terminal text to the system clipboard.
    ClipboardCopy,
    /// Paste from the system clipboard into the focused pane.
    ClipboardPaste,
}

/// Select which desktop events the host may request.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientSubscription {
    /// Accept commands and prompts without reporting local interactions.
    ControlOnly,
    /// Also allow the host to poll for interaction events.
    WithInteractions,
}

/// A request the desktop checks against the current host and window state.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientAction {
    /// Run a permitted desktop command.
    Do {
        /// Command identifier from the desktop allowlist.
        name: String,
    },

    /// Focus a placed block in the connected workspace.
    FocusBlock {
        /// Stable identity, independent of the terminal handle.
        block: BlockId,
    },
    /// Select a workspace window on this desktop.
    FocusWindow {
        /// Stable window ID from the current catalog.
        id: WindowId,
    },

    /// Pass a link through the desktop browser policy.
    OpenUrl {
        /// Link to open on the client machine.
        url: String,
    },
    /// Preview a file on the connected host.
    OpenFile {
        /// Absolute host path without control characters.
        path: String,
    },
}
