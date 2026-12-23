//! Apply a catalog to the panes, tabs and selection in this window.

use crate::workspace::{TabEdits, View, WorkspaceView};
use kade_protocol::api::window::{SplitPolicy, WindowView};

impl WorkspaceView {
    pub(crate) fn active_editor(&self) -> Option<&WindowView> {
        self.catalog.live_window(self.tabs.current().id)
    }
}
