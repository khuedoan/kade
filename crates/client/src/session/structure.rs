//! Admit a change before displaying it. Order writes and terminal input within one host.

mod launch;
mod mutation;
mod tracker;

use kade_protocol::ProcessRef;
use kade_protocol::api::window::LayoutEdit;
use launch::NewTerminal;
pub(crate) use launch::{Admission, LaunchBinding};
pub use launch::{LaunchDirectory, LaunchTarget};
pub use mutation::{Change, Reply, Resolution};
pub(crate) use mutation::{Handoff, WorkerEdit};
pub(crate) use tracker::{Completion, EditReceipt, StructureTracker};
pub use tracker::{ReadyEdit, Rejection, StructureRequest, Submission};

/// A window selection preserves the host's current block and zoom.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Focus {
    /// Activate the window, even if its first terminal is still starting.
    Window,
    /// Select a visible block in the full layout.
    Block(ProcessRef),
    /// Select a block and display it alone.
    Zoom(ProcessRef),
}

/// A pane to close and the title to show in Undo.
pub struct PaneClose {
    /// Only this process can be closed.
    pub process: ProcessRef,
    /// The view's label when it requested the close.
    pub title: String,
}

/// A proposed change to one tab. Local view keys identify pending viewers until launch.
pub(crate) enum StructureEdit {
    /// Change the geometry of a tab.
    Layout(LayoutEdit),
    /// Change the session selection without changing the input lease.
    Focus(Focus),
    /// Start a terminal only when the host admits its placement.
    Open(NewTerminal),
    /// Close a selection of panes with one Undo record.
    Close(Vec<PaneClose>),
}
