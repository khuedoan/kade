//! Apply a catalog to the panes, tabs and selection in this window.

use crate::settings::Settings;
use crate::workspace::{TabEdits, View, WorkspaceView};
use kade_protocol::api::window::{SplitPolicy, WindowView};

impl WorkspaceView {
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
