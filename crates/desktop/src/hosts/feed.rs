//! Share one set of host subscriptions for the lifetime of its windows.
use crate::hosts::HostViewId;
#[cfg(all(test, feature = "visual-tests"))]
mod marks;
#[cfg(all(test, feature = "visual-tests"))]
mod notifications;

use super::{Desktop, Host};
use crate::diagnostics::network::{History, Route};
use crate::hosts::forwarding::Forwards;
use crate::platform;
use crate::resume::{HostViews, ViewPreferences};
use gpui::prelude::*;
use gpui::{App, Entity, EventEmitter, Global, Task, WeakEntity};
use kade_client::host::{ActivityFeed, Change, HostActivity, ServerEngine, Snapshot};
use kade_client::hub::checkpoint::Checkpoint;
use kade_client::hub::{Hub, Update};
use kade_client::{Connection, Error};
use kade_protocol::BootId;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

struct HostClients {
    hub: Hub,
    views: HashMap<String, Vec<WeakEntity<Desktop>>>,
}

impl Global for HostClients {}

impl HostClients {
    fn install(cx: &mut App) {
        if cx.has_global::<Self>() {
            return;
        }
        let (hub, inbox) = Hub::new();
        cx.set_global(Self {
            hub,
            views: HashMap::new(),
        });
        cx.spawn(async move |cx| {
            while let Some(message) = inbox.next().await {
                cx.update(|cx| {
                    let clients = cx.global_mut::<Self>();
                    let Some(Update {
                        identity,
                        change,
                        current,
                        failure,
                    }) = clients.hub.receive(message)
                    else {
                        return;
                    };
                    let owner = clients
                        .views
                        .get(identity.as_ref())
                        .and_then(|views| views.iter().find_map(WeakEntity::upgrade));
                    if let Some(feed) =
                        owner.and_then(|view| view.read(cx).workspace.feed().cloned())
                    {
                        feed.update(cx, |feed, cx| {
                            feed.publish(change, current, failure.as_ref(), cx);
                        });
                    }
                });
            }
        })
        .detach();
    }
}

pub(crate) struct Joined {
    pub(crate) feed: Entity<Feed>,
    pub(crate) first: bool,
    pub(crate) saved: Option<Checkpoint<ViewPreferences>>,
}

pub(crate) fn join_host(host: &mut Host, cx: &mut Context<Desktop>) -> Joined {
    HostClients::install(cx);
    let key = host.identity().to_owned();
    let member = cx.weak_entity();
    let views = cx
        .global_mut::<HostClients>()
        .views
        .entry(key.clone())
        .or_default();
    views.retain(|view| view.upgrade().is_some());
    let owner = views.first().and_then(WeakEntity::upgrade);
    views.push(member.clone());

    let (feed, saved) = if let Some(view) = &owner {
        let workspace = &view.read(cx).workspace;
        let feed = workspace.feed().expect("a native view has a host feed");
        (feed.clone(), workspace.checkpoint())
    } else {
        let (views, saved) = HostViews::open(host, HostViewId::current(cx));
        (cx.new(|cx| Feed::new(host.clone(), views, cx)), saved)
    };
    feed.update(cx, |shared, cx| shared.reauthorize(host.clone(), cx));
    *host = feed.read(cx).host.clone();

    cx.on_release(move |app, cx| {
        let clients = cx.global_mut::<HostClients>();
        let Some(views) = clients.views.get_mut(&key) else {
            return;
        };

        views.retain(|view| *view != member && view.upgrade().is_some());
        if views.is_empty() {
            clients.views.remove(&key);
            clients.hub.disconnect(&key);
        } else if let Some(next) = views[0].upgrade() {
            app.workspace.release_view(HostViewId::of(&next));
            if app.client_control.owns_host_events() {
                app.transfer_host_events(next, cx);
            }
        }
        platform::refresh_badge(cx);
    })
    .detach();

    Joined {
        feed,
        first: owner.is_none(),
        saved,
    }
}

pub(crate) struct Feed {
    host: Host,
    pub(crate) views: Rc<HostViews>,
    current: Option<Snapshot>,
    connection: Option<Connection>,
    paths: Option<Task<()>>,
    pub(crate) network: History,
    pub(super) forwards: Forwards,
}

impl EventEmitter<Change> for Feed {}

impl Feed {
    pub(crate) fn server<'a>(&self, cx: &'a App) -> Option<&'a ServerEngine> {
        cx.global::<HostClients>().hub.server(self.host.identity())
    }

    pub(crate) fn request_scope(&self) -> Option<(Connection, BootId)> {
        let boot = self.current.as_ref()?.workspace.catalog.version.epoch;
        Some((self.connection.clone()?, boot))
    }

    fn new(host: Host, views: Rc<HostViews>, cx: &mut Context<Self>) -> Self {
        Self {
            host: cx.global_mut::<HostClients>().hub.connect(host),
            views,
            current: None,
            connection: None,
            paths: None,
            network: History::default(),
            forwards: Forwards::default(),
        }
    }

    fn publish(
        &mut self,
        change: Change,
        current: Option<Snapshot>,
        failure: Option<&Error>,
        cx: &mut Context<Self>,
    ) {
        if let Some(snapshot) = &current
            && matches!(change, Change::Workspace | Change::Connected(_))
        {
            self.views.marks.retain_tabs(snapshot.workspace.tabs());
        }
        self.current = current;
        match &change {
            Change::Connecting => self.network.connecting(),
            Change::Connected(connection) => {
                self.connection = Some(connection.clone());
                if let Some((_, boot)) = self.request_scope() {
                    let route = self
                        .host
                        .remote_client()
                        .map_or(Route::Local, |client| Route::from(client.selected_path()));
                    self.network.connected(boot, route);
                    self.follow_path(cx);
                }
            }
            Change::Disconnected => {
                self.connection = None;
                self.paths = None;
                self.network.disconnected(failure);
                if self.host.access_denied() {
                    self.forwards.clear();
                } else {
                    self.forwards.retain(|_, forward| !forward.automatic());
                }
            }
            Change::Workspace | Change::Notice(_) | Change::Activity => {}
        }
        cx.emit(change);
    }

    fn follow_path(&mut self, cx: &Context<Self>) {
        let Some(client) = self.host.remote_client().cloned() else {
            return;
        };
        let (sender, paths) = async_channel::bounded(8);
        let worker = cx.background_spawn(async move {
            client
                .watch_selected_path(move |path| {
                    let sender = sender.clone();
                    async move { sender.send(path).await.is_ok() }
                })
                .await;
        });
        self.paths = Some(cx.spawn(async move |feed, cx| {
            while let Ok(path) = paths.recv().await {
                if feed
                    .update(cx, |feed, cx| {
                        if feed.network.path_changed(Route::from(path)) {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            worker.await;
        }));
    }

    pub(crate) fn replacement_for(&self, previous: &Host) -> Option<Host> {
        (previous.access_denied()
            && !self.host.access_denied()
            && previous.identity() == self.host.identity())
        .then(|| self.host.clone())
    }

    pub(super) fn reauthorize(&mut self, host: Host, cx: &mut Context<Self>) {
        if self.host.identity() != host.identity()
            || !self.host.access_denied()
            || host.access_denied()
        {
            return;
        }

        cx.global_mut::<HostClients>()
            .hub
            .disconnect(self.host.identity());
        *self = Self::new(host, Rc::clone(&self.views), cx);
        cx.emit(Change::Disconnected);
    }
}

impl Desktop {
    pub(crate) fn follow_host(&mut self, cx: &mut Context<Self>) {
        let Some(feed) = self.workspace.feed().cloned() else {
            return;
        };
        if self.machines.active_host_window(cx) {
            self.workspace.select_view();
        }
        let shared = feed.clone();
        cx.observe_self(move |_, cx| {
            if shared.read(cx).views.marks.take_changed() {
                shared.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        cx.observe(&feed, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&feed, |app, feed, change, cx| {
            let shared = feed.read(cx);
            let current = shared.current.clone();
            match change {
                Change::Connecting => {}
                Change::Disconnected => {
                    if app.workspace.adopt_host(&feed, cx) {
                        app.stop_client_control(cx);
                        app.configure_client_control(cx);
                    }
                    app.disconnect_catalog();
                    platform::refresh_badge(cx);
                }
                Change::Connected(_) | Change::Workspace => {
                    if let Some(snapshot) = current {
                        app.receive_workspace(&snapshot.workspace, cx);
                        app.receive_activity(snapshot.activity, cx);
                    }
                }
                Change::Notice(event) => app.show_host_terminal_notice(event, cx),
                Change::Activity => {
                    if let Some(snapshot) = current {
                        app.receive_activity(snapshot.activity, cx);
                    }
                }
            }
            cx.notify();
        })
        .detach();

        if let Some(Snapshot {
            workspace,
            activity,
        }) = feed.read(cx).current.clone()
        {
            self.workspace.record_host_activity(activity);
            self.receive_workspace(&workspace, cx);
            platform::refresh_badge(cx);
        }
    }

    fn receive_activity(&mut self, activity: Arc<HostActivity>, cx: &mut Context<Self>) {
        platform::refresh_badge(cx);
        if Arc::ptr_eq(self.workspace.host_activity(), &activity) {
            return;
        }
        if self.workspace.host_activity().feed() == ActivityFeed::Live {
            self.show_host_program_notice(&activity, cx);
        }
        self.workspace.record_host_activity(activity);
    }
}
