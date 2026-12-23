use super::WorkspaceView;
use crate::resume::ViewPreferences;

impl WorkspaceView {
    pub(crate) const fn preferences(&self) -> &ViewPreferences {
        &self.preferences
    }

    pub(crate) fn remember_sidebar_open(&mut self, open: bool) {
        self.preferences.sidebar_open = open;
        self.save();
    }
}
