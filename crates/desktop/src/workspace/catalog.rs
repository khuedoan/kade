//! Apply a catalog to the panes, tabs and selection in this window.

use crate::settings::Settings;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabEdits, View, WorkspaceView};
use kade_client::PaneId;
use kade_protocol::api::window::{SplitPolicy, WindowView};

impl WorkspaceView {
    pub(crate) fn reconcile_layout_focus(
        &mut self,
        input: &mut InputState,
        overlay: &mut Overlay,
        previous: Option<PaneId>,
    ) {
        let next = self.layout().focused();
        if next != previous {
            input.leave_pane(self, overlay, previous);
            self.focus_on_input = next;
        }
    }

    pub(super) fn split_policy(&self, settings: &Settings) -> SplitPolicy {
        self.split_target()
            .and_then(|_| self.catalog.live())
            .map_or_else(
                || settings.config.workspace.split_policy(),
                |catalog| catalog.split_policy,
            )
    }

    pub(crate) fn active_editor(&self) -> Option<&WindowView> {
        self.catalog.live_window(self.tabs.current().id)
    }
}
