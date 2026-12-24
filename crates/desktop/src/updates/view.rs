//! Register one update window for the desktop.

mod render;
mod workflow;

use self::workflow::{CheckReason, Phase};
use super::installation::{Delivery, Installation, Offer, Package};
use super::preferences::Preferences;
use crate::running_pair::RunningPair;
use crate::window::APP_ID;
use anyhow::{Result, bail};
use gpui::{
    App, AppContext as _, Bounds, Entity, Global, Task, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use std::path::PathBuf;
use std::{env, io};

pub(crate) const NOTIFICATION_TAG: &str = "kade-desktop-update";

struct Service(Entity<Updates>);

impl Global for Service {}

#[derive(Clone, Copy, Default)]
enum Panel {
    #[default]
    Closed,
    Opening,
    Open(WindowHandle<Updates>),
}

struct Updates {
    directory: Result<PathBuf>,
    installation: Result<Delivery>,
    preferences: Preferences,
    preference_error: Option<String>,
    phase: Phase,
    notice: Option<String>,
    announced: Option<Offer>,
    timer: Option<Task<()>>,
    panel: Panel,
}

impl Updates {
    const fn daily_checks_enabled(&self) -> bool {
        self.preferences.daily && matches!(self.installation, Ok(Delivery::Installed(_)))
    }

    const fn is_personal(&self) -> bool {
        matches!(&self.installation, Ok(Delivery::Installed(installation)) if installation.is_personal())
    }

    const fn opens_with_local_status(&self) -> bool {
        matches!(&self.installation, Ok(Delivery::Installed(installation)) if installation.opens_with_local_status())
    }
}

pub(crate) fn install(running: io::Result<&RunningPair>, cx: &mut App) {
    let directory = kade_paths::config()
        .map(|path| path.join("desktop-updates"))
        .map_err(anyhow::Error::from);
    register(directory, configured_installation(running), cx);
}

fn configured_installation(running: io::Result<&RunningPair>) -> Result<Delivery> {
    let root = env::var_os("KADE_UPDATE_INSTALLATION").map(PathBuf::from);
    let catalog = env::var_os("KADE_UPDATE_CATALOG").map(PathBuf::from);
    match (root, catalog) {
        (None, None) => Package::detect(running?, &kade_paths::state()?)?
            .map_or_else(|| Ok(Delivery::External), Package::delivery),
        (Some(root), catalog) => {
            Installation::open(&root, catalog.as_deref(), running?).map(Delivery::Installed)
        }
        (None, Some(_)) => bail!("Set KADE_UPDATE_INSTALLATION with KADE_UPDATE_CATALOG"),
    }
}

fn register(directory: Result<PathBuf>, installation: Result<Delivery>, cx: &mut App) {
    let updates = cx.new(|cx| {
        let loaded = directory
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|dir| Preferences::read(dir).map_err(|error| format!("{error:#}")));
        let (preferences, preference_error) = match loaded {
            Ok(preferences) => (preferences, None),
            Err(error) => (Preferences::default(), Some(error)),
        };
        let mut updates = Updates {
            directory,
            installation,
            preferences,
            preference_error,
            phase: Phase::Idle,
            notice: None,
            announced: None,
            timer: None,
            panel: Panel::Closed,
        };
        updates.schedule(cx);
        if updates.daily_checks_enabled() {
            updates.check(CheckReason::Daily, cx);
        }
        updates
    });
    cx.set_global(Service(updates));
}

pub(crate) fn show(cx: &mut App) {
    let Some(updates) = cx.try_global::<Service>().map(|service| service.0.clone()) else {
        return;
    };
    let panel = updates.read(cx).panel;
    match panel {
        Panel::Opening => return,
        Panel::Open(handle) => {
            if handle
                .update(cx, |view, window, cx| {
                    window.activate_window();
                    view.open(cx);
                })
                .is_ok()
            {
                return;
            }
        }
        Panel::Closed => {}
    }

    updates.update(cx, |updates, cx| {
        updates.panel = Panel::Opening;
        updates.open(cx);
    });
    let bounds = Bounds::centered(None, size(px(550.), px(385.)), cx);
    let model = updates.clone();
    let opening = cx.open_window(
        WindowOptions {
            app_id: Some(APP_ID.into()),
            titlebar: Some(TitlebarOptions {
                title: Some("Kade Updates".into()),
                ..TitlebarOptions::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(375.), px(310.))),
            ..WindowOptions::default()
        },
        move |_, _| model,
    );
    cx.spawn(async move |cx| {
        let opened = opening.await;
        updates.update(cx, |updates, _| {
            updates.panel = match opened {
                Ok(handle) => Panel::Open(handle),
                Err(error) => {
                    tracing::warn!(%error, "Cannot open the update window");
                    Panel::Closed
                }
            };
        });
    })
    .detach();
}

#[cfg(test)]
#[cfg(feature = "visual-tests")]
mod tests;
