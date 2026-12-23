//! Apply ordered structure changes to the workspace and its input.

use super::hosted_tabs::LayoutFocus;
use super::tab_ownership::{PrunedTerminal, TerminalRemoval};
use crate::workspace::WorkspaceView;
use kade_client::session::structure::{
    Change, Focus, LaunchTarget, PaneClose, ReadyEdit, Rejection, Resolution, StructureRequest,
    Submission,
};
use kade_protocol::WindowId;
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

impl WorkspaceView {
    pub(crate) fn split_target(&self) -> Option<WindowId> {
        let id = self.tabs.current().id;
        self.catalog.accepts_split(id).then_some(id)
    }
}
