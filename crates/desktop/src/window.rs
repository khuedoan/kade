mod events;
pub(crate) mod input;
pub(crate) mod overlay;
mod placement;
pub(crate) use self::placement::Placement;
pub(crate) mod pointer;
pub(crate) mod render;
pub(crate) mod titlebar;
pub(crate) mod toolbar;

use super::sidebar::Sidebar;
use crate::actions::control::Control;
use crate::activity::ActivityPanel;
use crate::blocks::preview::Previews;
use crate::components::feedback::Feedback;
use crate::connection::Host;
use crate::hosts::{HostDeck, Hosts, Machines, RemoteConnections, WindowSpec};
use crate::notifications::ProgramNotices;
use crate::panels::Dock;
#[cfg(target_os = "macos")]
use crate::platform::macos;
use crate::resume::ViewPreferences;
#[cfg(feature = "scene")]
use crate::scene;
use crate::settings::Settings;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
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
pub(crate) const CONNECT_NOTICE_DELAY: Duration = Duration::from_secs(1);

pub(crate) fn open_window(
    cx: &mut App,
    mut request: WindowSpec,
) -> Task<anyhow::Result<WindowHandle<HostDeck>>> {
    if request.machines.is_empty() {
        return Task::ready(Err(anyhow::anyhow!(
            "Cannot open a window without a machine"
        )));
    }
    let cascade = request.placement.is_none()
        && cx
            .windows()
            .into_iter()
            .any(|w| w.downcast::<HostDeck>().is_some());
    let (display_id, bounds) = Placement::restore(request.placement, cx);
    cx.open_window(
        WindowOptions {
            display_id,
            window_bounds: (!cascade).then_some(bounds),
            app_id: Some(APP_ID.into()),

            #[cfg(target_os = "macos")]
            window_min_size: Some(titlebar::minimum_size()),
            #[cfg(target_os = "macos")]
            titlebar: Some(TitlebarOptions {
                appears_transparent: true,
                traffic_light_position: Some(point(
                    px(titlebar::LIGHT_INSET),
                    px(titlebar::LIGHT_INSET),
                )),
                ..Default::default()
            }),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),

            #[cfg(target_os = "linux")]
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        },
        move |w, cx| {
            #[cfg(target_os = "macos")]
            macos::configure_metal(w);

            request.placement = Placement::capture(w, cx).or(request.placement);
            cx.new(|cx| HostDeck::new(request, w, cx))
        },
    )
}

pub(crate) struct Desktop {
    pub(crate) workspace: WorkspaceView,
    pub(crate) machines: Machines,

    pub(crate) client_control: Control,

    pub(crate) activity: ActivityPanel,
    pub(crate) program_notices: ProgramNotices,

    pub(crate) focus: FocusHandle,

    pub(crate) input: InputState,

    pub(crate) previews: Previews,
    pub(crate) feedback: Feedback,

    pub(crate) settings: Settings,

    pub(crate) sidebar: Sidebar,
    pub(crate) panel: Dock,
    pub(crate) overlay: Overlay,

    pub(crate) grid: Grid,
}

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

impl Desktop {
    pub(crate) fn new(
        mut host: Host,
        host_name: Option<String>,
        hosts: WeakEntity<Hosts>,
        view: View,
        preferences: Option<&ViewPreferences>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pairing =
            cfg!(any(target_os = "ios", target_os = "android")) && host.is_this_computer();
        let joined = (view.native_io() && !pairing).then(|| hosts::join_host(&mut host, cx));
        let first = joined.as_ref().is_some_and(|join| join.first);
        let feed = joined.as_ref().map(|join| join.feed.clone());
        Self::observe_window(w, cx);

        let (config, shortcuts) = settings::load(cx);

        let mut app = Self {
            workspace: WorkspaceView::new(
                (host, host_name),
                view,
                feed,
                cx,
                Self::event_sender(cx),
            ),
            machines: Machines {
                hosts,
                access: RemoteConnections::access(cx),
            },

            client_control: Control::new(first, w, cx),

            activity: ActivityPanel::default(),
            program_notices: ProgramNotices::new(),

            focus: cx.focus_handle(),

            input: InputState::new(shortcuts),
            previews: Previews::default(),
            feedback: Feedback::default(),

            settings: Settings::new(config, w),

            sidebar: Sidebar::default(),
            panel: Dock::default(),
            overlay: Overlay::default(),

            grid: Grid::new(cx),
        };

        cx.on_blur(&app.focus, w, |app, _, cx| {
            if let Some(palette) = &mut app.overlay.palette {
                palette.query.blur();
                cx.notify();
            }
        })
        .detach();
        if pairing {
            app.overlay
                .run_connect_palette(&mut app.workspace, &mut app.input, None);
            return app;
        }
        app.open_panes(joined.and_then(|join| join.saved), preferences);

        if !app.workspace.view().native_io() {
            #[cfg(feature = "scene")]
            if let View::Scene(services) = app.workspace.view() {
                if !services.connects_immediately() {
                    app.input.start_initial_input();
                } else if app.workspace.host().is_this_computer() {
                    scene::connect(&mut app, cx);
                }
            }
            return app;
        }

        if cx.has_global::<RemoteConnections>() {
            Self::watch_selection(w, cx);
        }
        app.input.start_initial_input();
        if let Some(error) = settings::startup_error(cx) {
            app.feedback.show(error, cx);
        } else {
            app.configure_client_control(cx);

            if first && !app.workspace.saves_checkpoints() {
                app.feedback
                    .show("Layout changes in this window will not be saved.", cx);
            }
        }

        app.workspace.save();
        let desktop = cx.weak_entity();
        cx.defer(move |cx| update_if_alive(&desktop, cx, Self::follow_host));

        app
    }

    fn observe_window(w: &mut Window, cx: &Context<Self>) {
        cx.observe_window_activation(w, |app, w, cx| {
            if w.is_window_active() {
                if app.machines.is_visible_host(cx) {
                    app.workspace.select_view();
                }
                #[cfg(target_os = "macos")]
                if app.workspace.view().native_io() {
                    macos::update_motion_preference(cx);
                }

                app.workspace
                    .send_terminal_focus(&app.settings, &app.machines, cx);
            } else {
                if let Some(palette) = &mut app.overlay.palette {
                    palette.query.blur();
                }
                // Mobile permission dialogs also deactivate the window. Native capture stops on backgrounding.
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                app.overlay.stop_camera();
                app.workspace.report_terminal_focus(None);
                app.cancel_pane_drag();
                app.input.cancel_pending_input(&mut app.workspace);
            }

            cx.notify();
        })
        .detach();

        cx.observe_window_appearance(w, |app, w, cx| {
            app.settings.system_light = settings::system_light(w);
            app.workspace.update_colors(&app.settings);
            cx.notify();
        })
        .detach();
    }

    fn open_panes(
        &mut self,
        saved: Option<Checkpoint<ViewPreferences>>,
        preferences: Option<&ViewPreferences>,
    ) {
        if let Some(mut saved) = saved {
            if let View::OpeningTab(tab) = self.workspace.view() {
                saved.active = Some(*tab);
            }
            self.restore_view_checkpoint(saved);
        }
        if let Some(preferences) = preferences {
            self.workspace.restore_presentation(preferences);
        }

        self.sidebar.set_tabs_open(
            self.settings
                .config
                .workspace
                .sidebar_open
                .unwrap_or_else(|| self.workspace.preferences().sidebar_open),
        );

        self.settings
            .apply_config_preferences(&self.workspace, &mut self.activity);
    }

    pub(crate) fn on_ready<T: 'static>(
        cx: &Context<Self>,
        task: impl Future<Output = T> + 'static,
        update: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        cx.spawn(async move |view, cx| {
            let result = task.await;
            update_if_alive(&view, cx, |app, cx| update(app, result, cx));
        })
    }

    pub(crate) fn focus_id(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if !self.workspace.layout().contains(id)
            || !self.raise_floating_pane(self.workspace.tabs().active(), id)
        {
            return;
        }

        self.focus_visible_id(id, cx);
    }

    pub(crate) fn focus_visible_id(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let previous = self.workspace.layout().focused();
        if Some(id) != previous {
            self.input
                .leave_pane(&mut self.workspace, &mut self.overlay, previous);
        }

        self.workspace.focus_view_pane(id);
        if self.workspace.panes().contains_key(&id) {
            self.workspace.reattach_closed_pane(&self.settings, id);
        } else {
            self.panel.focused = false;
        }
        self.workspace
            .send_terminal_focus(&self.settings, &self.machines, cx);

        if Some(id) != previous {
            self.publish_selection();
            if self.workspace.file_block(id).is_some()
                || previous.is_some_and(|pane| self.workspace.file_block(pane).is_some())
            {
                self.publish_files(self.workspace.tabs().current().id, cx);
            }
            self.workspace.save();
        }

        cx.notify();
    }
}
