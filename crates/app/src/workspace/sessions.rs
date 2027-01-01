use crate::actions;
use crate::actions::{
    Command, NameEntry, Page, Palette, PaletteItems, SessionAction, SessionSearch, WindowSession,
};
use crate::components::feedback::{ErrorDisplay, Feedback};
use crate::cycle::{AtEdge, Cycle};
use crate::hosts::{HostViewId, sessions as remote_sessions};
use crate::window::Desktop;
use crate::window::input::{InputState, PendingEvent, PendingInput};
use crate::window::overlay::Overlay;
use crate::workspace::{TabView, WorkspaceView};
use gpui::{Context, Window};
use kade_client::session::structure::Rejection;
use kade_client::workspace::SessionSave;
use kade_config::commands::Builtin;
use kade_protocol::api::session::SessionView;
use kade_protocol::{SessionId, WindowId};
use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::Arc;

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

impl Desktop {
    pub(crate) fn browse_session(&mut self, id: SessionId, cx: &Context<Self>) {
        self.workspace.reveal_session(id);
        self.show_session(Some(id), cx);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn show_linked_session(&mut self, id: SessionId, cx: &mut Context<Self>) {
        self.overlay
            .dismiss_palette(&mut self.workspace, &mut self.input);
        self.workspace.reveal_session(id);
        self.workspace.set_session_scope(&mut self.input, Some(id));

        let workspace = &mut self.workspace;
        if !workspace.active_tab_in_scope()
            && let Some(entry) = workspace
                .catalog
                .selected_window(workspace.tabs.current().id, Some(id), None)
                .cloned()
        {
            self.show_host_window(entry, None);
        }

        self.workspace.focus_on_input = self.workspace.focused_pane();
        self.sidebar.request_tab_reveal();
        cx.notify();
    }

    pub(crate) fn show_session(&mut self, session: Option<SessionId>, cx: &Context<Self>) {
        self.workspace.cancel_session_save();
        let was_visible = self.workspace.active_tab_in_scope();
        self.workspace.set_session_scope(&mut self.input, session);

        if self.workspace.active_tab_in_scope() {
            if !was_visible {
                self.show_tab(self.workspace.tabs.active(), cx);
                self.workspace.save();
            }
        } else {
            self.follow_selection(session, cx);
        }
    }

    pub(crate) fn session_saved(
        &mut self,
        result: kade_client::Result<SessionView>,
        cx: &mut Context<Self>,
    ) {
        let (input, reply) = self
            .workspace
            .opening_session
            .take()
            .map_or((None, None), |opening| (Some(opening.input), opening.reply));
        let result = result.map_err(|error| error.to_string());
        if let (Ok(session), Some(input)) = (&result, input) {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
            if self.new_tab_in(None, Some(session.id), cx) {
                self.replay_input(input, None, cx);
            } else if let Some(reply) = reply {
                drop(reply.try_send(Err(format!(
                    "Created session {} but could not open a tab",
                    session.id
                ))));
                return;
            }
        }
        if let Some(reply) = reply {
            drop(reply.try_send(result));
        } else if let Err(error) = result {
            self.show_host_error(error, ErrorDisplay::SessionPicker, cx);
        }
    }

    pub(crate) fn open_session_picker(&mut self, notice: Option<String>, cx: &Context<Self>) {
        let palette = Palette {
            notice,
            load: remote_sessions::search(self, cx),
            target: Some(
                self.workspace
                    .scoped_session()
                    .map_or(Command::ShowAllTabs, |(id, _)| Command::BrowseSession(id)),
            ),
            page: Page::Sessions(self.session_search(cx)),
            ..Default::default()
        };
        self.overlay
            .open_palette(&mut self.workspace, &mut self.input, palette);
    }

    pub(crate) fn session_search(&self, cx: &Context<Self>) -> SessionSearch {
        let host = self.workspace.host.identity().to_owned();
        let mut seen: HashSet<_> = self
            .workspace
            .catalog
            .sessions()
            .unwrap_or_default()
            .iter()
            .map(|session| (host.clone(), session.id))
            .collect();

        let mut search = SessionSearch {
            current_host: self.workspace.host_display_name(),
            ..Default::default()
        };

        self.for_each_labeled_host(cx, |app, view, host, _| {
            if view == HostViewId::current(cx) {
                search.current_host = host;
                return;
            }

            let Some(live) = app.workspace.catalog.live_sessions() else {
                return;
            };

            let identity = app.workspace.host.identity().to_owned();
            search.other.extend(
                live.iter()
                    .filter(|session| seen.insert((identity.clone(), session.id)))
                    .map(|session| WindowSession {
                        view,
                        session: session.clone(),
                        host: host.clone(),
                    }),
            );
        });

        search
    }

    pub(crate) fn browse_host_session(
        &mut self,
        view: HostViewId,
        session: SessionId,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.focus_in_host(view, w, cx, |app, cx| {
            app.workspace.catalog.live_sessions().is_some()
                && app.try_run(&Command::BrowseSession(session), w, cx)
        }) {
            self.open_session_picker(Some("Session is no longer available".into()), cx);
            return false;
        }
        true
    }
}

impl Overlay {
    pub(crate) fn edit_session(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        id: Option<SessionId>,
    ) {
        self.open_palette(
            workspace,
            input,
            Palette::new(Page::Entry(NameEntry::Session(id))),
        );
    }
}

impl WorkspaceView {
    fn reveal_session(&mut self, id: SessionId) {
        let expanded = self.preferences.sidebar_collapsed_sessions.remove(&id)
            || self.preferences.sidebar_host_collapsed;
        self.preferences.sidebar_host_collapsed = false;
        if expanded && self.preferences.session_scope == Some(id) {
            self.save();
        }
    }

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

    pub(crate) fn assign_session(
        &mut self,
        feedback: &mut Feedback,
        selection: Vec<WindowId>,
        session: Option<SessionId>,
    ) {
        let edit = self
            .catalog
            .assign_tabs(selection, session, Some(self.tabs.current().id));
        self.update_tab(feedback, edit);
    }

    pub(crate) fn order_session(&mut self, feedback: &mut Feedback, order: SessionOrder) {
        self.update_tab(feedback, self.catalog.order_session(order.id, order.before));
    }

    pub(crate) fn create_session(
        &mut self,
        input: &mut InputState,
        name: Option<String>,
        reply: Option<SessionReply>,
    ) -> Result<(), Rejection> {
        let work = self
            .catalog
            .save_session_work(&self.host, SessionSave::Create(name))?;

        input.cancel_pending_input(self);
        self.opening_session = Some(OpeningSession {
            input: PendingInput::default(),
            reply,
        });
        self.start(work);
        Ok(())
    }

    pub(crate) fn rename_session(&mut self, id: SessionId, name: String) -> Result<(), Rejection> {
        let work = self
            .catalog
            .save_session_work(&self.host, SessionSave::Rename(id, name))?;
        self.start(work);
        Ok(())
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

    pub(crate) fn adjacent_session(&self, cycle: Cycle) -> Option<SessionId> {
        let sessions = self.catalog.live_sessions()?;
        if sessions.len() < 2 {
            return None;
        }

        let current = self.current_session();
        let index = sessions.iter().position(|s| Some(s.id) == current);
        Some(cycle.select(sessions, index, AtEdge::Wrap)?.id)
    }

    pub(crate) fn session_order(
        &self,
        target: Option<SessionId>,
        step: isize,
    ) -> Option<SessionOrder> {
        let id = target.or(self.preferences.session_scope)?;
        let sessions = self.catalog.live_sessions()?;
        let from = sessions.iter().position(|session| session.id == id)?;
        let to = from
            .checked_add_signed(step)
            .filter(|&to| to < sessions.len())?;
        let before = sessions
            .get(to + usize::from(from < to))
            .map(|entry| entry.id);
        Some(SessionOrder { id, before })
    }

    pub(crate) fn session_items<'a>(&'a self, query: &str, mode: &'a Page) -> PaletteItems<'a> {
        if let Page::TabSession(tab) = mode
            && !self.can_assign_session(tab)
        {
            return Vec::new();
        }

        let sessions = self.catalog.sessions().unwrap_or_default();
        let search = match mode {
            Page::Commands(commands) => Some(&commands.sessions),
            Page::Sessions(search) => Some(search),
            _ => None,
        };
        let host = search.map_or("", |s| s.current_host.as_str());

        let mut results: Vec<_> = sessions
            .iter()
            .filter(|entry| actions::matches_query(query, [&entry.name, host]))
            .filter_map(|entry| {
                let id = entry.id;
                let command = match mode {
                    Page::Sessions(_) | Page::Commands(_) => Command::BrowseSession(id),
                    Page::ManageSessions(SessionAction::Rename) => Command::EditSession(id),
                    Page::ManageSessions(SessionAction::Remove) => {
                        if !self.catalog.empty_session(id) {
                            return None;
                        }

                        Command::DeleteSession(id)
                    }
                    Page::TabSession(tab) => Command::AssignTabSession(tab.clone(), Some(id)),
                    _ => return None,
                };

                let detail = if search.is_some() { host } else { "Session" };
                Some((command, entry.name.as_str(), detail))
            })
            .collect();

        if let Page::TabSession(tab) = mode
            && actions::matches_query(query, ["No session"])
        {
            results.push((
                Command::AssignTabSession(tab.clone(), None),
                "No session",
                "",
            ));
        }

        if matches!(mode, Page::Sessions(_)) {
            if actions::matches_query(query, ["All tabs"]) {
                results.push((Command::ShowAllTabs, "All tabs", ""));
            }

            if self.catalog.connected() && actions::matches_query(query, ["New session"]) {
                results.push((Command::Action(Builtin::NewSession), "New session", ""));
            }
        }

        let Some(search) = search else {
            return results;
        };

        results.extend(
            search
                .other
                .iter()
                .filter(|entry| actions::matches_query(query, [&entry.session.name, &entry.host]))
                .map(|entry| {
                    (
                        Command::BrowseHostSession {
                            host: entry.view,
                            session: entry.session.id,
                        },
                        entry.session.name.as_str(),
                        entry.host.as_str(),
                    )
                }),
        );

        results.extend(
            search
                .remote
                .iter()
                .filter(|entry| actions::matches_query(query, [&entry.session.name, &entry.label]))
                .map(|entry| {
                    (
                        Command::BrowseRemoteSession {
                            host: Arc::clone(&entry.host),
                            session: entry.session.id,
                        },
                        entry.session.name.as_str(),
                        entry.label.as_ref(),
                    )
                }),
        );

        results
    }

    pub(crate) fn scoped_session(&self) -> Option<(SessionId, &str)> {
        let id = self.preferences.session_scope?;
        Some((id, self.catalog.session_name(id)?))
    }

    pub(crate) fn cancel_session_save(&mut self) {
        self.catalog.cancel_session_save();
        self.opening_session = None;
    }
}
