use super::WorkspaceView;

impl WorkspaceView {
    pub(crate) fn remember_sidebar_open(&mut self, open: bool) {
        self.preferences.sidebar_open = open;
        self.save();
    }
}
