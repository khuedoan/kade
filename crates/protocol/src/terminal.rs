//! Terminal attachments, input, replay and control messages.

/// Open a terminal or workspace stream through a publisher.
pub const TERMINAL_SERVICE: u8 = 1;

mod address;
mod control;
mod decoder;
mod error;
mod grid_size;
mod input;
mod names;
mod position;
mod snapshot;
mod status;

use crate::{BlockId, BootId, ProcessId, ProcessRef};
pub use address::{Address, AttachMode, AttachRequest, BOUND, PendingAttachment};
pub use control::{Claim, ControlState, PaneControlStatus, PaneController};
pub use decoder::{Decoder, Event, SnapshotMarker};
pub use error::TerminalError;
pub use grid_size::GridSize;
pub use input::{Input, Intent, KeyAction, KeyEvent, MouseAction, MouseButton, ViewInput};
pub use kade_session::terminal::{Grid as Geometry, valid_name};
pub use names::pane_display_name;
pub use position::{FocusMode, Position, ResumeRequest};
pub use snapshot::{snapshot_spans, uses_default_cursor};
pub use status::{Activity, ProgramStatus, TerminalNotice, display_title, parse_header_color};

/// Maximum aggregate size of one screen or history record on the wire.
pub const SNAPSHOT_RECORD_LIMIT: usize = 8 * 1024 * 1024;

/// Open an active attachment that can resume after a disconnect.
pub const ATTACH: u8 = b'D';
/// Open a resumable attachment without asking for focus.
pub const WATCH: u8 = b'F';
/// Attach an ordinary terminal that draws plain VT output.
pub const PLAIN_ATTACH: u8 = b'a';

/// Accept user input that can request automatic focus.
pub const USER_INPUT: u8 = b'I';
/// Send input that the PTY owner encodes. An empty reply means the host rejected it.
pub const INTENT: u8 = b'%';
/// Report the number of live updates applied by this viewer.
pub const VIEW_PROGRESS: u8 = b'P';
/// Maximum distance between a command's screen and the host's current screen.
pub const OUTPUT_WINDOW: usize = 128;
/// Deliver a focus report to a program that still requests mode 1004.
pub const FOCUS_REPORT: u8 = b'H';
/// Echo after the host has processed preceding input on this attachment.
pub const INPUT_FENCE: u8 = b'&';

/// Request output after a saved position.
pub const RESUME: u8 = b'R';
/// Set the replay position at the start of a fresh snapshot.
pub const CURSOR: u8 = b'v';
/// Confirm the position before sending missed output.
pub const RESUMED: u8 = b'q';
/// Live text from a terminal program for the focused viewer's clipboard.
pub const CLIPBOARD_WRITE: u8 = b'w';
/// Set the initial grid size without advancing the replay sequence.
pub const INITIAL_SIZE: u8 = b'y';

/// Change size ownership for this attachment only.
pub const SIZE_CLAIM: u8 = b'Z';
/// Acknowledge a size claim or notify a waiter that it now controls the grid.
pub const SIZE_STATE: u8 = b'z';
/// Use the input controller's grid, or request an unowned split.
pub const FIT: u8 = b'S';

/// Request, take or release control of the pane.
pub const CONTROL_CLAIM: u8 = b'C';
/// Report the control state of the receiving attachment.
pub const CONTROL_STATE: u8 = b'c';
/// Subscribe to the owner and queue of a pane.
pub const CONTROL_WATCH: u8 = b'W';
/// Report the owner and queue to a subscriber.
pub const CONTROL_STATUS: u8 = b'G';

#[cfg(test)]
mod tests;
