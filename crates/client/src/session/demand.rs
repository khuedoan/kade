//! Content requests carry the identity last displayed by this view.

use crate::PaneId;
use crate::terminal::ScreenStatus;
use crate::terminal::viewer::InputSender;
use kade_protocol::ProcessRef;

/// Number of background terminals a view keeps ready for a quick return.
pub const RECENT_PANES: usize = 4;

/// What made a view request a stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    /// The focused tile is about to draw.
    Focus,
    /// Another tile is about to draw.
    Show,
    /// A view or a host connection became active again.
    Resume,
    /// The user asked to reconnect a disconnected viewer.
    Retry,
    /// A stream ended after the catalog had already confirmed a new host run.
    Disconnected,
}

/// The state of a terminal in one view.
#[derive(Clone, Copy)]
pub struct ViewTerminal<'a> {
    /// The handle that the view displays.
    pub name: &'a str,
    /// The last process displayed in this tile.
    pub process: Option<ProcessRef>,
    /// The state of the visible screen.
    pub status: &'a ScreenStatus,
}

/// What the view still needs from an existing screen.
#[derive(Clone, Copy)]
pub struct Retention<'a> {
    /// Local tile key.
    pub pane: PaneId,
    /// Bound process. A new launch may have no binding yet.
    pub process: Option<ProcessRef>,
    /// The state of the visible screen.
    pub status: &'a ScreenStatus,
    /// Input queued for this viewer.
    pub input: Option<&'a InputSender>,
    /// Undo still needs this screen.
    pub restoring: bool,
}
