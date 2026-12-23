//! Apply ordered structure changes to the workspace and its input.

use super::hosted_tabs::LayoutFocus;
use super::tab_ownership::{PrunedTerminal, TerminalRemoval};
use kade_client::session::structure::{
    Change, Focus, LaunchTarget, PaneClose, ReadyEdit, Rejection, Resolution, StructureRequest,
    Submission,
};
use std::time::Duration;

struct StructureEffects {
    presentation: Presentation,
    notice: kade_client::Result<Option<Duration>>,
    next: Option<ReadyEdit>,
}

#[derive(Clone, Copy)]
struct Presentation {
    cancel_drag: bool,
    selection: SelectionEffect,
}

#[derive(Clone, Copy)]
enum SelectionEffect {
    Keep,
    FollowCatalog,
    RestoreTab(usize),
    RestoreTerminal,
}
