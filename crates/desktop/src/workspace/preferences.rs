use super::WorkspaceView;
use crate::components::WORKSPACE_SIDEBAR_WIDTH;
use crate::resume::ViewPreferences;
use kade_protocol::SessionId;

impl WorkspaceView {
    pub(crate) fn restore_presentation(&mut self, preferences: &ViewPreferences) {
        self.preferences.clone_from(preferences);
    }

    pub(crate) const fn preferences(&self) -> &ViewPreferences {
        &self.preferences
    }

    pub(crate) fn remember_sidebar_open(&mut self, open: bool) {
        self.preferences.sidebar_open = open;
        self.save();
    }

    pub(crate) fn remember_sidebar_width(&mut self, width: i32) {
        let stored = (width != WORKSPACE_SIDEBAR_WIDTH).then_some(width);
        if self.preferences.sidebar_width != stored {
            self.preferences.sidebar_width = stored;
            self.save();
        }
    }

    pub(crate) fn toggle_sidebar_group(&mut self, session: Option<SessionId>) {
        if let Some(session) = session {
            let collapsed = &mut self.preferences.sidebar_collapsed_sessions;
            if !collapsed.remove(&session) {
                collapsed.insert(session);
            }
        } else {
            self.preferences.sidebar_host_collapsed = !self.preferences.sidebar_host_collapsed;
        }

        self.save();
    }
}
