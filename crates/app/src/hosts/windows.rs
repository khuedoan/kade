//! One entry per native workspace, independent of the tabs on each machine.

use super::preferences::{self, MAX_WINDOWS, SavedWindow, WindowSet};
use super::{Desktop, Host, HostDeck, Hosts, RemoteConnections};
use crate::hosts::HostViewId;
use crate::resume::ViewPreferences;
use crate::window::{self, Placement};
use crate::workspace::WorkspaceView;
use async_channel::Sender;
use gpui::{App, AppContext as _, Context, Task, Window, WindowHandle, WindowId};
use kade_protocol::{SessionId, WindowId as TabId};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct WindowSpec {
    pub(crate) machines: Vec<(Host, Option<String>)>,
    pub(crate) placement: Option<Placement>,
    pub(crate) tab: Option<TabId>,
    pub(super) sidebar_width: Option<i32>,
    pub(super) views: BTreeMap<String, ViewPreferences>,
}

impl WindowSpec {
    pub(crate) const fn new(machines: Vec<(Host, Option<String>)>) -> Self {
        Self {
            machines,
            placement: None,
            tab: None,
            sidebar_width: None,
            views: BTreeMap::new(),
        }
    }

    pub(crate) fn for_tab(
        workspace: &WorkspaceView,
        tab: TabId,
        session: Option<SessionId>,
    ) -> Self {
        let mut request = Self::new(vec![(workspace.host().clone(), None)]);
        request.tab = Some(tab);
        let mut preferences = workspace.preferences().clone();
        preferences.session_scope = session;
        request
            .views
            .insert(workspace.host().identity().to_owned(), preferences);
        request
    }
}

pub(super) struct OpenWindows {
    live: Vec<(WindowId, WindowSpec)>,
    last: Option<WindowSpec>,
    updates: Option<Sender<WindowSet<SavedWindow>>>,
    opening: usize,
}

impl OpenWindows {
    fn writer(dir: PathBuf, cx: &App) -> Sender<WindowSet<SavedWindow>> {
        let (updates, pending) = async_channel::bounded(1);
        let mut writer = Some(cx.background_spawn(async move {
            while let Ok(snapshot) = pending.recv().await {
                if preferences::save_windows(&dir, &snapshot).is_err() {
                    tracing::warn!("Cannot save open windows");
                }
            }
        }));
        let stop = updates.clone();
        cx.on_app_quit(move |_| {
            stop.close();
            let task = writer.take();
            async move {
                if let Some(task) = task {
                    task.await;
                }
            }
        })
        .detach();
        updates
    }

    pub(super) fn new(directory: Option<PathBuf>, cx: &App) -> Self {
        cx.on_window_closed(|cx, id| {
            let windows = Self::get(cx);
            let Some(index) = windows.live.iter().position(|(key, _)| *key == id) else {
                return;
            };
            let (_, mut request) = windows.live.remove(index);
            if windows.live.is_empty() {
                request.tab = None;
                windows.last = Some(request);
            }
            windows.save();
        })
        .detach();
        Self {
            live: Vec::new(),
            last: None,
            updates: directory.map(|dir| Self::writer(dir, cx)),
            opening: 0,
        }
    }

    fn get(cx: &mut App) -> &mut Self {
        &mut cx.global_mut::<RemoteConnections>().windows
    }

    fn save(&self) {
        if self.opening > 0 {
            return;
        }
        let Some(updates) = &self.updates else {
            return;
        };
        let state = if let Some(last) = &self.last {
            let Some(last) = SavedWindow::capture(last) else {
                return;
            };
            WindowSet::Closed(last)
        } else {
            let windows: Vec<_> = self
                .live
                .iter()
                .rev()
                .filter_map(|(_, request)| SavedWindow::capture(request))
                .take(MAX_WINDOWS)
                .collect();
            if windows.is_empty() {
                return;
            }
            WindowSet::Open(windows)
        };
        drop(updates.force_send(state));
    }

    fn request(&mut self, id: WindowId) -> Option<&mut WindowSpec> {
        self.live
            .iter_mut()
            .find(|(key, _)| *key == id)
            .map(|(_, request)| request)
    }

    fn frame(&mut self, id: WindowId, placement: Placement) {
        if let Some(request) = self.request(id)
            && request.placement != Some(placement)
        {
            request.placement = Some(placement);
            self.save();
        }
    }
}

impl HostDeck {
    pub(crate) fn open_windows(
        cx: &mut App,
        requests: Vec<WindowSpec>,
    ) -> Task<anyhow::Result<WindowHandle<Self>>> {
        OpenWindows::get(cx).opening += 1;
        cx.spawn(async move |cx| {
            let mut front = Err(anyhow::anyhow!("No workspace window to open"));
            for request in requests.into_iter().rev() {
                let result = cx.update(|cx| window::open_window(cx, request)).await;
                match result {
                    Err(error) if front.is_ok() => {
                        tracing::warn!(%error, "Cannot reopen a workspace window");
                    }
                    result => front = result,
                }
            }
            cx.update(|cx| {
                let windows = OpenWindows::get(cx);
                windows.opening -= 1;
                windows.save();
            });
            front
        })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn reopen(cx: &mut App) -> Option<Task<anyhow::Result<WindowHandle<Self>>>> {
        let windows = OpenWindows::get(cx);
        if windows.opening != 0 || !windows.live.is_empty() {
            return None;
        }
        let request = windows.last.clone()?;
        Some(Self::open_windows(cx, vec![request]))
    }

    pub(super) fn watch_window(&self, request: WindowSpec, w: &mut Window, cx: &mut Context<Self>) {
        let id = w.window_handle().window_id();
        let windows = OpenWindows::get(cx);
        windows.last = None;
        windows.live.push((id, request));

        cx.observe_window_bounds(w, Self::save_frame).detach();
        cx.observe_window_display(w, Self::save_frame).detach();
        cx.observe_window_activation(w, move |_, w, cx| {
            if w.is_window_active() {
                let windows = OpenWindows::get(cx);
                if let Some(i) = windows.live.iter().position(|(key, _)| *key == id)
                    && i + 1 < windows.live.len()
                {
                    let entry = windows.live.remove(i);
                    windows.live.push(entry);
                    windows.save();
                }
            }
        })
        .detach();

        cx.observe(&self.hosts, move |_, hosts, cx| {
            let hosts = hosts.read(cx);
            let machines = hosts.machines(cx);
            let active = hosts.active_view();
            let active = &active.read(cx).workspace;
            let tab = active.active_editor().map(|tab| tab.id);
            let width = hosts.sidebar_width.saved_resize();
            let windows = OpenWindows::get(cx);
            if let Some(request) = windows.request(id) {
                let changed = request
                    .machines
                    .iter()
                    .map(|(host, _)| host.identity())
                    .ne(machines.iter().map(|(host, _)| host.identity()));
                if changed || width.is_some_and(|value| Some(value) != request.sidebar_width) {
                    request
                        .views
                        .retain(|key, _| machines.iter().any(|(host, _)| host.identity() == key));
                    request.machines = machines;
                    request.tab = tab;
                    request.sidebar_width = width.or(request.sidebar_width);
                    windows.save();
                }
            }
        })
        .detach();
    }

    fn save_frame(_: &mut Self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(placement) = Placement::capture(w, cx) {
            OpenWindows::get(cx).frame(w.window_handle().window_id(), placement);
        }
    }
}

impl Hosts {
    fn machines(&self, cx: &App) -> Vec<(Host, Option<String>)> {
        let mut views = self.views.iter().collect::<Vec<_>>();
        views.sort_by_key(|view| HostViewId::of(&view.desktop) != self.active);
        views
            .into_iter()
            .map(|view| {
                let workspace = &view.desktop.read(cx).workspace;
                let name = workspace
                    .has_reported_host_name()
                    .then(|| workspace.host_display_name());
                (workspace.host().clone(), name)
            })
            .collect()
    }
}

impl Desktop {
    pub(crate) fn watch_selection(w: &Window, cx: &mut Context<Self>) {
        let id = w.window_handle().window_id();
        cx.observe_self(move |app, cx| {
            if !app.workspace.catalog().connected() {
                return;
            }
            let workspace = &app.workspace;
            let identity = workspace.host().identity();
            let visible = app.machines.is_visible_host(cx);
            let windows = OpenWindows::get(cx);
            let Some(request) = windows.request(id) else {
                return;
            };
            let mut changed = request.views.get(identity) != Some(workspace.preferences());
            if changed {
                request
                    .views
                    .insert(identity.to_owned(), workspace.preferences().clone());
            }
            if visible
                && request
                    .machines
                    .first()
                    .is_some_and(|(host, _)| host.identity() == identity)
            {
                let tab = workspace.active_editor().map(|entry| entry.id);
                changed |= request.tab != tab;
                request.tab = tab;
            }
            if changed {
                windows.save();
            }
        })
        .detach();
    }

    pub(crate) fn new_window(&mut self, w: &Window, cx: &mut Context<Self>) {
        let id = w.window_handle().window_id();
        let Some(mut request) = OpenWindows::get(cx).request(id).cloned() else {
            return;
        };
        if self.workspace.catalog().connected() {
            request.tab = self.workspace.active_editor().map(|tab| tab.id);
            request.views.insert(
                self.workspace.host().identity().to_owned(),
                self.workspace.preferences().clone(),
            );
        }
        request.placement = Placement::capture(w, cx).map(Placement::cascade);
        Self::open_view(request, cx);
    }

    pub(crate) fn open_view(request: WindowSpec, cx: &mut Context<Self>) {
        if !cx.has_global::<RemoteConnections>() {
            return;
        }
        let opening = HostDeck::open_windows(cx, vec![request]);
        Self::on_ready(cx, opening, |app, result, cx| {
            if let Err(error) = result {
                app.feedback
                    .show(format!("Cannot open another view. {error}"), cx);
            }
        })
        .detach();
    }
}
