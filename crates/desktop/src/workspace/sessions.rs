use crate::window::input::{InputState, PendingEvent, PendingInput};
use crate::workspace::{TabView, WorkspaceView};
use kade_protocol::api::session::SessionView;
use kade_protocol::{SessionId, WindowId};

#[derive(Clone, Copy)]
pub(crate) struct SessionOrder {
    id: SessionId,
    before: Option<SessionId>,
}

type SessionReply = async_channel::Sender<Result<SessionView, String>>;

pub(super) struct OpeningSession {
    input: PendingInput,
    reply: Option<SessionReply>,
}

impl WorkspaceView {
    pub(crate) fn active_tab_in_scope(&self) -> bool {
        self.tab_in_scope(self.tabs.current())
    }

    pub(crate) fn tab_in_scope(&self, tab: &TabView) -> bool {
        self.preferences
            .session_scope
            .is_none_or(|scope| self.tab_session(tab) == Some(scope))
    }

    pub(crate) fn tab_session(&self, tab: &TabView) -> Option<SessionId> {
        self.catalog.window_session(tab.id, tab.session)
    }
}
