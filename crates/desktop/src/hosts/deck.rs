use super::{Host, HostDeck, HostView, Hosts, Machines};
use crate::actions::Command;
use crate::cycle::{AtEdge, Cycle};
use crate::hosts::HostViewId;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::workspace::{View, WorkspaceView};
use gpui::{AppContext as _, Context, Entity, Window};
use kade_client::connection::PeerId;
use kade_protocol::SessionId;
use std::mem;

#[derive(Clone, Copy)]
pub(crate) enum RemoteView {
    Open(HostViewId),
    Denied(HostViewId),
}

impl RemoteView {
    pub(super) const fn id(self) -> HostViewId {
        match self {
            Self::Open(id) | Self::Denied(id) => id,
        }
    }
}

impl Hosts {
    pub(super) fn sort_views(&mut self) {
        for key in self.views.iter().map(|view| &view.identity) {
            if !self.order.contains(key) {
                self.order.push(key.clone());
            }
        }

        self.views
            .sort_by_cached_key(|view| self.order.iter().position(|saved| saved == &view.identity));
    }

    fn open(
        &mut self,
        host: Host,
        name: String,
        view: View,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Desktop> {
        let identity = host.identity().to_owned();
        if let Some(existing) = self.views.iter().find(|view| view.identity == identity) {
            let desktop = &existing.desktop;
            if let Some(feed) = desktop.read(cx).workspace.feed().cloned() {
                feed.update(cx, |shared, cx| shared.reauthorize(host, cx));
            }
            return desktop.clone();
        }

        let deck = cx.weak_entity();
        let desktop = cx.new(|cx| Desktop::new(host, Some(name), deck, view, None, w, cx));
        if let Some(width) = self.sidebar_width.saved_resize() {
            desktop.update(cx, |app, _| app.workspace.remember_sidebar_width(width));
        }

        self.views.push(HostView {
            identity,
            desktop: desktop.clone(),
        });
        self.sort_views();
        desktop
    }

    fn activate(&mut self, next: HostViewId) -> Option<HostViewId> {
        (self.active != next && self.index(next).is_some())
            .then(|| mem::replace(&mut self.active, next))
    }

    fn remove(&mut self, id: HostViewId) {
        self.views
            .retain(|view| HostViewId::of(&view.desktop) != id);
        self.filters.forget(id);
    }
}

impl Machines {
    pub(crate) fn remote_view(
        &self,
        peer: &PeerId,
        current: &Host,
        cx: &Context<Desktop>,
    ) -> Option<RemoteView> {
        self.host_state(cx)?.views.iter().find_map(|view| {
            let id = HostViewId::of(&view.desktop);
            let host = if id == HostViewId::current(cx) {
                current
            } else {
                view.desktop.read(cx).workspace.host()
            };
            let client = host.remote_client()?;
            (client.target_id() == peer).then(|| {
                if client.access_denied() {
                    RemoteView::Denied(id)
                } else {
                    RemoteView::Open(id)
                }
            })
        })
    }

    pub(super) fn open(
        &self,
        host: Host,
        name: String,
        session: Option<SessionId>,
        cx: &mut Context<Desktop>,
    ) {
        let origin = HostViewId::current(cx);
        let Some(window) = self.host_window(cx) else {
            return;
        };

        HostDeck::defer(window, cx, move |deck, w, cx| {
            let hosts = &deck.hosts;
            if hosts.read(cx).view(origin).is_none() {
                return;
            }

            let next = hosts.update(cx, |hosts, cx| hosts.open(host, name, View::Window, w, cx));
            next.update(cx, |app, cx| {
                activate(app, w, cx);
                #[cfg(any(target_os = "ios", target_os = "android"))]
                if origin != HostViewId::current(cx)
                    && let Some(previous) = hosts.read(cx).view(origin)
                    && previous.read(cx).workspace.host().is_this_computer()
                {
                    hosts.update(cx, |hosts, cx| {
                        hosts.remove(origin);
                        cx.notify();
                    });
                }
                app.workspace.remember_host_name(cx);

                if let Some(session) = session {
                    app.run(&Command::BrowseSession(session), w, cx);
                }
            });
        });
    }

    pub(crate) fn switch_host(
        &self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        id: HostViewId,
        w: &Window,
        cx: &mut Context<Desktop>,
    ) {
        if id != HostViewId::current(cx)
            && let Some(next) = self.host_view(id, cx)
        {
            input.cancel_pending_input(workspace);
            next.update(cx, |app, cx| activate(app, w, cx));
        }
    }

    pub(crate) fn step_host(
        &self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        cycle: Cycle,
        w: &Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(hosts) = self.host_state(cx)
            && let Some(index) = hosts.index(HostViewId::current(cx))
            && let Some(view) = cycle.select(&hosts.views, Some(index), AtEdge::Wrap)
        {
            self.switch_host(workspace, input, HostViewId::of(&view.desktop), w, cx);
        }
    }

    pub(crate) fn disconnect_host(
        &self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        w: &Window,
        cx: &mut Context<Desktop>,
    ) {
        if !self.multiple_hosts(cx) {
            return;
        }

        if self.is_visible_host(cx) {
            self.step_host(workspace, input, Cycle::Previous, w, cx);
        }

        workspace.close_event_stream();
        let id = HostViewId::current(cx);
        self.update(cx, |hosts, cx| {
            hosts.remove(id);
            cx.notify();
        });
    }
}

pub(crate) fn activate(app: &mut Desktop, w: &Window, cx: &mut Context<Desktop>) {
    let id = HostViewId::current(cx);
    let Some(hosts) = app.machines.hosts.upgrade() else {
        return;
    };

    let previous = hosts.update(cx, |hosts, cx| {
        let previous = hosts.activate(id)?;
        cx.notify();
        Some(previous)
    });

    if let Some(previous) = previous {
        if hosts.read(cx).activity_scroll.is_some() {
            app.sidebar.open_tabs(&app.settings, &mut app.workspace);
        }

        app.sidebar.request_tab_reveal();
        app.panel.focused = false;
        app.panel.invalidate();

        let hosts = hosts.downgrade();
        cx.defer(move |cx| {
            let Some(hosts) = hosts.upgrade() else { return };

            let hosts = hosts.read(cx);
            if hosts.active != previous
                && let Some(previous) = hosts.view(previous)
            {
                previous.update(cx, |old, cx| {
                    if old.overlay.sidebar_filter_palette().is_some() {
                        old.overlay
                            .dismiss_palette(&mut old.workspace, &mut old.input);
                    }

                    old.overlay.stop_camera();
                    old.workspace.report_terminal_focus(None);
                    old.workspace.hide_terminals(&mut old.input);
                    old.input.release_all(&mut old.workspace);
                    old.cancel_pane_drag();
                    cx.notify();
                });
            }
        });
    }

    w.activate_window();
    app.workspace.select_view();
    if previous.is_some() {
        app.workspace
            .send_terminal_focus(&app.settings, &app.machines, cx);
    }
    cx.notify();
}
