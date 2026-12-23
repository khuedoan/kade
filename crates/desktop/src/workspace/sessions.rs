use crate::window::input::{InputState, PendingEvent, PendingInput};
use crate::workspace::{TabView, WorkspaceView};
use kade_protocol::api::session::SessionView;
use kade_protocol::{SessionId, WindowId};
use std::ops::ControlFlow;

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
    pub(crate) fn set_session_scope(&mut self, input: &mut InputState, session: Option<SessionId>) {
        if self.preferences.session_scope == session {
            return;
        }

        input.exit_copy_mode(self);
        self.cancel_session_save();
        self.preferences.session_scope = session;
        input.cancel_pending_input(self);
        self.save();
    }

    pub(crate) fn queue_session_input<F: FnOnce() -> PendingEvent>(
        &mut self,
        event: F,
    ) -> ControlFlow<Result<(), ()>, F> {
        match &mut self.opening_session {
            Some(opening) => ControlFlow::Break(opening.input.push(event)),
            None => ControlFlow::Continue(event),
        }
    }

    pub(crate) fn cancel_opening_session(&mut self) {
        if self.opening_session.take().is_some() {
            self.catalog.cancel_session_save();
        }
    }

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

    pub(crate) fn current_tab_session(&self) -> Option<SessionId> {
        self.tab_session(self.tabs.current())
    }

    pub(crate) fn current_session(&self) -> Option<SessionId> {
        self.preferences
            .session_scope
            .or_else(|| self.current_tab_session())
    }

    pub(crate) fn movable_session_tab(&self) -> Option<WindowId> {
        if self.catalog.live_sessions()?.is_empty() || !self.active_tab_in_scope() {
            return None;
        }

        Some(self.host_tab(self.tabs.active())?.id)
    }

    pub(crate) fn cancel_session_save(&mut self) {
        self.catalog.cancel_session_save();
        self.opening_session = None;
    }
}
