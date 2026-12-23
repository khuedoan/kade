pub(crate) mod input;
mod placement;
pub(crate) use self::placement::Placement;
pub(crate) mod pointer;
pub(crate) mod titlebar;

use super::sidebar::Sidebar;
use crate::actions::control::Control;
use crate::activity::ActivityPanel;
use crate::blocks::preview::Previews;
use crate::components::feedback::Feedback;
use crate::connection::Host;
use crate::hosts::{RemoteConnections, WindowSpec};
use crate::notifications::ProgramNotices;
use crate::panels::Dock;
#[cfg(target_os = "macos")]
use crate::platform::macos;
use crate::resume::ViewPreferences;
#[cfg(feature = "scene")]
use crate::scene;
use crate::settings::Settings;
use crate::workspace::grid::Grid;
use crate::workspace::{View, WorkspaceView};
use crate::{hosts, settings};
#[cfg(target_os = "linux")]
use gpui::WindowDecorations;
use gpui::prelude::*;
use gpui::{App, AppContext, FocusHandle, Task, WeakEntity, Window, WindowHandle, WindowOptions};
#[cfg(target_os = "macos")]
use gpui::{TitlebarOptions, point, px};
use kade_client::PaneId;
use kade_client::hub::checkpoint::Checkpoint;
use kade_client::terminal::ScreenStatus as Status;
use std::time::Duration;
pub(crate) const APP_ID: &str = "dev.kade";
const SIDEBAR_BUTTON_INSET: f32 = 42.;
pub(crate) fn reply_once<T>(channel: &async_channel::Sender<T>, value: T) {
    assert!(
        !matches!(
            channel.try_send(value),
            Err(async_channel::TrySendError::Full(_))
        ),
        "a desktop request can have only one reply"
    );
}

pub(crate) fn update_if_alive<T: 'static>(
    target: &WeakEntity<T>,
    cx: &mut impl AppContext,
    update: impl FnOnce(&mut T, &mut Context<T>),
) {
    if let Some(entity) = target.upgrade() {
        entity.update(cx, update);
    }
}

pub(crate) fn with_progress<V: 'static, P: Send + 'static, T: Send + 'static>(
    cx: &Context<V>,
    run: impl FnOnce(&async_channel::Sender<P>) -> T + Send + 'static,
    progress: impl Fn(&mut V, P) + 'static,
    finish: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
) -> Task<()> {
    let (sender, updates) = async_channel::bounded(1);
    let worker = cx.background_spawn(async move { run(&sender) });

    cx.spawn(async move |view, cx| {
        while let Ok(value) = updates.recv().await {
            let Some(view) = view.upgrade() else { return };

            view.update(cx, |app, cx| {
                progress(app, value);
                cx.notify();
            });
        }

        let result = worker.await;
        update_if_alive(&view, cx, |app, cx| finish(app, result, cx));
    })
}
