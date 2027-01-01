mod deck;
mod feed;
mod forwarding;
pub(crate) mod pairing;
pub(crate) mod preferences;
mod remote;
pub(crate) mod saved;
pub(crate) mod sessions;
mod shared;
mod windows;

pub(crate) use self::deck::{RemoteView, activate};
pub(super) use self::feed::{Feed, join_host};
pub(crate) use self::preferences::initial_windows;
pub(crate) use self::remote::RemoteConnections;
pub(crate) use self::windows::WindowSpec;
use super::workspace::focus_history::FocusHistory;
use crate::actions::Confirmation;
use crate::connection::Host;
use crate::sidebar::Sidebar;
use crate::sidebar::filter::{Choice, Filters};
use crate::window::{Desktop, update_if_alive};
use crate::workspace::{View, WorkspaceView};
use gpui::prelude::*;
use gpui::{App, Entity, EntityId, ScrollHandle, WeakEntity, Window, WindowHandle};
use kade_client::connection::Access;
use kade_client::update::Pending as PendingUpdate;
use kade_protocol::SessionId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct HostViewId(EntityId);

impl HostViewId {
    pub(crate) fn current(cx: &Context<Desktop>) -> Self {
        Self(cx.entity_id())
    }

    pub(crate) fn of(view: &Entity<Desktop>) -> Self {
        Self(view.entity_id())
    }

    pub(crate) fn weak(view: &WeakEntity<Desktop>) -> Self {
        Self(view.entity_id())
    }

    pub(crate) fn key(self) -> u64 {
        self.0.as_u64()
    }

    #[cfg(test)]
    pub(crate) fn fixture(value: u64) -> Self {
        Self(EntityId::from(value))
    }
}

/// A Kade window with a shared host list and an active desktop.
#[cfg_attr(
    not(feature = "scene"),
    expect(
        unreachable_pub,
        reason = "Only isolated scenes expose the typed GPUI root"
    )
)]
pub struct HostDeck {
    hosts: Entity<Hosts>,
    title: String,
}

pub(crate) struct Hosts {
    views: Vec<HostView>,
    order: Vec<String>,

    sidebar_filter: String,
    filters: Filters<HostViewId>,
    pub(crate) sidebar_width: super::sidebar::resize::SidebarWidth,
    pub(crate) tab_scroll: ScrollHandle,
    pub(crate) activity_scroll: Option<ScrollHandle>,

    active: HostViewId,
    window: WindowHandle<HostDeck>,
    pub(crate) focus_history: FocusHistory,
    pub(crate) open_panel: Option<String>,
}

struct HostView {
    identity: String,
    desktop: Entity<Desktop>,
}

impl Hosts {
    fn active_view(&self) -> Entity<Desktop> {
        self.view(self.active)
            .expect("active host belongs to this window")
    }

    fn index(&self, id: HostViewId) -> Option<usize> {
        self.views
            .iter()
            .position(|view| HostViewId::of(&view.desktop) == id)
    }

    fn view(&self, id: HostViewId) -> Option<Entity<Desktop>> {
        Some(self.views[self.index(id)?].desktop.clone())
    }
}

impl HostDeck {
    pub(crate) fn new(request: WindowSpec, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut tab = request.tab;
        let views = request.machines.iter().cloned().map(|(host, name)| {
            let view = tab.take().map_or(View::Window, View::OpeningTab);
            (host, name, view)
        });

        let deck = Self::with_views(views, Some(&request), w, cx);
        if let Some(width) = request.sidebar_width {
            deck.hosts.update(cx, |hosts, _| {
                hosts.sidebar_width = super::sidebar::resize::SidebarWidth::new(Some(width));
            });
        }
        deck.watch_window(request, w, cx);
        deck
    }

    pub(crate) fn with_views(
        views: impl IntoIterator<Item = (Host, Option<String>, View)>,
        request: Option<&WindowSpec>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let order = request.map_or_else(Vec::new, |_| {
            preferences::sidebar_order().unwrap_or_else(|_| {
                tracing::warn!("Cannot restore sidebar host order");
                Vec::new()
            })
        });
        let hosts = cx.new(|cx: &mut Context<Hosts>| {
            let deck = cx.weak_entity();
            let views: Vec<_> = views
                .into_iter()
                .map(|(host, name, view)| {
                    let identity = host.identity().to_owned();
                    let saved = request.and_then(|window| window.views.get(&identity));
                    let desktop =
                        cx.new(|cx| Desktop::new(host, name, deck.clone(), view, saved, w, cx));
                    HostView { identity, desktop }
                })
                .collect();

            let mut hosts = Hosts {
                active: HostViewId::of(&views[0].desktop),
                sidebar_width: super::sidebar::resize::SidebarWidth::new(
                    views[0]
                        .desktop
                        .read(cx)
                        .workspace
                        .preferences()
                        .sidebar_width,
                ),

                filters: Filters::new(
                    views[0]
                        .desktop
                        .read(cx)
                        .settings
                        .config
                        .workspace
                        .activity_group,
                ),
                views,
                order,

                sidebar_filter: String::new(),
                tab_scroll: ScrollHandle::new(),
                activity_scroll: None,

                window: w
                    .window_handle()
                    .downcast::<Self>()
                    .expect("HostDeck is the window root"),
                focus_history: FocusHistory::default(),
                open_panel: super::settings::initial_panel(cx),
            };
            hosts.sort_views();
            hosts
        });

        cx.observe(&hosts, |_, _, cx| cx.notify()).detach();

        Self {
            hosts,
            title: String::new(),
        }
    }

    pub(crate) fn offer_update(&self, update: PendingUpdate, cx: &mut Context<Self>) {
        use crate::actions::{Page, Palette};
        self.hosts.read(cx).active_view().update(cx, |app, cx| {
            app.overlay.open_palette(
                &mut app.workspace,
                &mut app.input,
                Palette::new(Page::Answer(Confirmation::Restart(update))),
            );
            cx.notify();
        });
    }

    pub(crate) fn active(&self, cx: &App) -> Entity<Desktop> {
        self.hosts.read(cx).active_view()
    }

    pub(crate) fn machines<'a>(&self, cx: &'a App) -> impl Iterator<Item = &'a Entity<Desktop>> {
        self.hosts.read(cx).views.iter().map(|view| &view.desktop)
    }

    pub(crate) fn defer(
        window: WindowHandle<Self>,
        cx: &mut App,
        update: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.defer(move |cx| {
            if window.update(cx, update).is_err() && cx.windows().contains(&window.into()) {
                tracing::warn!("Cannot update the Kade window");
            }
        });
    }
}

impl Render for HostDeck {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hosts = self.hosts.read(cx);
        let active = hosts.active_view();
        let app = active.read(cx);

        let mut title = if hosts.views.len() > 1 || app.workspace.has_reported_host_name() {
            format!("Kade · {}", app.workspace.host_display_name())
        } else {
            "Kade".to_owned()
        };
        if cfg!(target_os = "macos")
            && let Some(name) = app
                .workspace
                .current_session()
                .and_then(|id| app.workspace.catalog().session_name(id))
        {
            title.push_str(" · ");
            title.push_str(name);
        }

        if self.title != title {
            w.set_window_title(&title);
            self.title = title;
        }

        if !app.focus.contains_focused(w, cx) {
            app.focus.clone().focus(w, cx);
        }

        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            use crate::components::chrome::{self, Pressable as _};
            use gpui::{Role, div, rgb};

            let inset = w.insets().effective();
            let ui = active.read(cx).settings.ui();
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(ui.canvas))
                .pt(inset.top)
                .pb(inset.bottom)
                .pl(inset.left)
                .pr(inset.right)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .overflow_hidden()
                        .child(active),
                )
                .when(Desktop::android_keys(w), |root| {
                    let keys = [
                        ("Paste", "ctrl-shift-v"),
                        ("Esc", "escape"),
                        ("Tab", "tab"),
                        ("^C", "ctrl-c"),
                        ("←", "left"),
                        ("↓", "down"),
                        ("↑", "up"),
                        ("→", "right"),
                    ];
                    root.child(
                        chrome::pane_rail(ui)
                            .gap_0()
                            .px_0()
                            .children(keys.into_iter().map(|(label, key)| {
                                div()
                                    .id(key)
                                    .role(Role::Button)
                                    .aria_label(label)
                                    .flex_1()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_sm()
                                    .text_color(rgb(ui.text))
                                    .child(label)
                                    .on_press(move |_, w, cx| {
                                        w.dispatch_keystroke(
                                            gpui::Keystroke::parse(key).expect("keyboard shortcut"),
                                            cx,
                                        );
                                    })
                            })),
                    )
                })
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        active
    }
}

/// The other machines in the same window.
pub(crate) struct Machines {
    pub(crate) hosts: WeakEntity<Hosts>,
    pub(crate) access: Access,
}

impl Desktop {
    // The current view is already borrowed by GPUI. Read it through self.
    pub(crate) fn host_views<'a>(
        &'a self,
        cx: &'a Context<Self>,
    ) -> impl Iterator<Item = (HostViewId, &'a Self)> {
        let current = HostViewId::current(cx);
        self.machines
            .host_state(cx)
            .into_iter()
            .flat_map(|hosts| &hosts.views)
            .map(move |host| {
                let id = HostViewId::of(&host.desktop);
                let app = if id == current {
                    self
                } else {
                    host.desktop.read(cx)
                };
                (id, app)
            })
    }

    pub(crate) fn for_each_labeled_host<'a>(
        &'a self,
        cx: &'a Context<Self>,
        mut visit: impl FnMut(&'a Self, HostViewId, String, bool),
    ) {
        let hosts: Vec<_> = self
            .host_views(cx)
            .map(|(id, app)| (id, app.workspace.host_display_name(), app))
            .collect();

        for (index, (id, name, app)) in hosts.iter().enumerate() {
            let label = if hosts
                .iter()
                .any(|(other, label, _)| other != id && label == name)
            {
                let hint = app.workspace.host().remote_client().map_or_else(
                    || format!("{}", index + 1),
                    |client| format!("{:.8}", client.target_id()),
                );
                format!("{hint} · {name}")
            } else {
                name.clone()
            };

            visit(app, *id, label, hosts.len() > 1);
        }
    }

    pub(crate) fn host_label(&self, owner: HostViewId, cx: &Context<Self>) -> Option<String> {
        let mut label = None;
        self.for_each_labeled_host(cx, |_, id, name, _| {
            if id == owner {
                label = Some(name);
            }
        });
        label
    }

    pub(crate) fn for_each_sidebar_host<'a>(
        &'a self,
        cx: &'a Context<Self>,
        mut visit: impl FnMut(&'a Self, HostViewId, String, bool),
    ) {
        let Some(filters) = self.machines.sidebar_options(cx) else {
            return;
        };

        self.for_each_labeled_host(cx, |host, id, name, multiple| {
            let online = host.workspace.catalog().connected();
            if filters.includes(id, online) {
                visit(host, id, name, multiple);
            }
        });
    }

    pub(crate) fn other_hosts<'a>(
        &'a self,
        cx: &'a Context<Self>,
    ) -> impl Iterator<Item = (HostViewId, &'a Self)> {
        let current = HostViewId::current(cx);
        self.host_views(cx).filter(move |(id, _)| *id != current)
    }

    pub(crate) fn focus_in_host(
        &mut self,
        host: HostViewId,
        w: &Window,
        cx: &mut Context<Self>,
        focus: impl FnOnce(&mut Self, &mut Context<Self>) -> bool,
    ) -> bool {
        if host == HostViewId::current(cx) {
            return focus(self, cx);
        }
        let Some(view) = self.machines.host_view(host, cx) else {
            return false;
        };

        view.update(cx, |app, cx| {
            if !focus(app, cx) {
                return false;
            }

            activate(app, w, cx);
            true
        })
    }

    pub(crate) fn toggle_sidebar_group(
        &mut self,
        host: HostViewId,
        session: Option<SessionId>,
        cx: &mut Context<Self>,
    ) {
        if host == HostViewId::current(cx) {
            self.workspace.toggle_sidebar_group(session);
        } else if let Some(view) = self.machines.host_view(host, cx) {
            view.update(cx, |app, cx| {
                app.workspace.toggle_sidebar_group(session);
                cx.notify();
            });
        }

        cx.notify();
    }
}

impl Machines {
    pub(crate) fn active_host_window(&self, cx: &Context<Desktop>) -> bool {
        self.is_visible_host(cx)
            && self
                .host_window(cx)
                .is_some_and(|window| cx.active_window() == Some(window.into()))
    }

    pub(crate) fn choose_sidebar_option(
        &self,
        sidebar: &mut Sidebar,
        choice: Choice<HostViewId>,
        cx: &mut Context<Desktop>,
    ) {
        self.update(cx, |hosts, cx| {
            let ids = hosts
                .views
                .iter()
                .map(|view| HostViewId::of(&view.desktop))
                .collect::<Vec<_>>();
            hosts.filters.apply(choice, &ids);

            if let Some(scroll) = &hosts.activity_scroll {
                scroll.scroll_to_item(0);
            }

            cx.notify();
        });

        sidebar.request_tab_reveal();
        cx.notify();
    }

    pub(crate) fn save_sidebar_width(
        &self,
        workspace: &mut WorkspaceView,
        width: i32,
        cx: &mut Context<Desktop>,
    ) {
        workspace.remember_sidebar_width(width);

        let others: Vec<_> = self
            .host_state(cx)
            .into_iter()
            .flat_map(|hosts| &hosts.views)
            .filter(|view| HostViewId::of(&view.desktop) != HostViewId::current(cx))
            .map(|view| view.desktop.clone())
            .collect();

        for desktop in others {
            desktop.update(cx, |desktop, _| {
                desktop.workspace.remember_sidebar_width(width);
            });
        }
    }

    pub(crate) fn reorder_hosts(
        &self,
        workspace: &WorkspaceView,
        source: HostViewId,
        destination: HostViewId,
        cx: &mut App,
    ) {
        if source == destination {
            return;
        }

        self.update(cx, |hosts, cx| {
            let (Some(from), Some(to)) = (hosts.index(source), hosts.index(destination)) else {
                return;
            };

            let destination_key = hosts.views[to].identity.clone();
            let view = hosts.views.remove(from);
            let source_key = view.identity.clone();
            hosts.views.insert(to, view);

            hosts.order.retain(|key| key != &source_key);
            let index = hosts.order.iter().position(|key| key == &destination_key);
            let index = index.map_or(hosts.order.len(), |index| index + usize::from(from < to));
            hosts.order.insert(index, source_key);

            if workspace.view().native_io()
                && preferences::save_sidebar_order(&hosts.order).is_err()
            {
                tracing::warn!("Cannot save sidebar host order");
            }

            cx.notify();
        });
    }

    pub(crate) fn host_in_foreground(
        &self,
        workspace: &WorkspaceView,
        cx: &Context<Desktop>,
    ) -> bool {
        let Some(window) = cx.active_window() else {
            return false;
        };
        if Some(window) == self.host_window(cx).map(Into::into) {
            return self.is_visible_host(cx);
        }
        let Some(feed) = workspace.feed() else {
            return false;
        };
        window
            .downcast::<HostDeck>()
            .and_then(|other| other.read(cx).ok())
            .is_some_and(|deck| {
                deck.hosts.read(cx).active_view().read(cx).workspace.feed() == Some(feed)
            })
    }

    pub(crate) fn update(
        &self,
        cx: &mut impl gpui::AppContext,
        update: impl FnOnce(&mut Hosts, &mut Context<Hosts>),
    ) {
        update_if_alive(&self.hosts, cx, update);
    }

    pub(crate) fn host_state<'a>(&self, cx: &'a App) -> Option<&'a Hosts> {
        Some(self.hosts.upgrade()?.read(cx))
    }

    pub(crate) fn sidebar_options<'a>(&self, cx: &'a App) -> Option<&'a Filters<HostViewId>> {
        self.host_state(cx).map(|hosts| &hosts.filters)
    }

    pub(crate) fn host_view(&self, id: HostViewId, cx: &App) -> Option<Entity<Desktop>> {
        self.host_state(cx)?.view(id)
    }

    pub(crate) fn host_window(&self, cx: &App) -> Option<WindowHandle<HostDeck>> {
        Some(self.host_state(cx)?.window)
    }

    pub(crate) fn sidebar_filter<'a>(&self, cx: &'a App) -> &'a str {
        self.host_state(cx)
            .map_or("", |hosts| &hosts.sidebar_filter)
    }

    pub(crate) fn set_sidebar_filter(&self, filter: &str, cx: &mut App) {
        if self.sidebar_filter(cx) != filter {
            self.update(cx, |hosts, cx| {
                filter.clone_into(&mut hosts.sidebar_filter);
                cx.notify();
            });
        }
    }

    pub(crate) fn multiple_hosts(&self, cx: &App) -> bool {
        self.host_state(cx)
            .is_some_and(|hosts| hosts.views.len() > 1)
    }

    pub(crate) fn is_visible_host(&self, cx: &Context<Desktop>) -> bool {
        self.host_state(cx)
            .is_some_and(|hosts| hosts.active == HostViewId::current(cx))
    }
}
