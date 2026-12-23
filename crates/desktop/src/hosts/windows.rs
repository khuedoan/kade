//! One entry per native workspace, independent of the tabs on each machine.

use super::preferences::{self, MAX_WINDOWS, SavedWindow, WindowSet};
use super::{Desktop, Host, HostDeck, Hosts, RemoteConnections};
use crate::resume::ViewPreferences;
use crate::window::{self, Placement};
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
}
