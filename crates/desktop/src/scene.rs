//! A desktop rendered with in-memory settings and a local PTY event boundary.
//!
//! Call [`prepare`] once per application, then open a GPUI window with [`new`].
//! Use [`Workspace::driver`] to deliver host replies and inspect Kade's view.
//! Send keyboard and pointer events through GPUI's `Window` as in the application.

#[cfg(all(test, feature = "visual-tests", debug_assertions))]
mod bounds;
mod host;
#[cfg(all(test, feature = "visual-tests"))]
mod isolation;
#[cfg(all(target_os = "macos", feature = "frame-trace"))]
pub mod metal;
mod paints;
mod state;

pub(super) use self::host::Services;
pub use self::host::{HostEvent, HostStream, Input, TerminalEvent};
pub(super) use self::paints::Paints;
pub use self::paints::SurfacePaints;
pub use self::state::{PaneState, State};
pub use super::hosts::HostDeck as Workspace;
use super::settings;
use crate::connection::Host;
use crate::session::TEST_BOOT;
use crate::startup;
use crate::window::Desktop;
use crate::workspace::View;
use anyhow::Result;
use gpui::{App, Context, Entity, Window};
#[cfg(feature = "visual-tests")]
use kade_client::PaneId;
pub use kade_config::commands::Builtin;
pub use kade_protocol::terminal::GridSize;

#[cfg(all(test, feature = "visual-tests"))]
pub(crate) const PALETTE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-p"
} else {
    "alt-p"
};

/// Install the desktop's bundled fonts and defaults without starting a file watcher.
///
/// # Panics
/// Panics if GPUI cannot load the bundled fonts.
pub fn prepare(cx: &mut App) {
    startup::register_fonts(cx);
    settings::prepare_scene(cx, None).expect("default settings have no Lua source");
}

/// Apply the same Lua configuration as the desktop, including theme and key bindings.
///
/// # Errors
/// Returns the configuration error if validation fails. The current settings are preserved.
pub fn configure(lua: &str, cx: &mut App) -> Result<()> {
    settings::prepare_scene(cx, Some(lua))
}

/// Build the root of a fresh GPUI window. No profile is read or saved.
///
/// # Panics
/// Panics if [`prepare`] was omitted or the window was opened with a different root type.
#[must_use]
pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Workspace {
    let local = (local_host(), None, View::Scene(Services::default()));
    Workspace::with_views([local], None, window, cx)
}

fn local_host() -> Host {
    Host::local("scene".into(), || {
        panic!("scene attempted to start a server")
    })
}

pub(crate) fn connect(app: &mut Desktop, cx: &mut Context<Desktop>) {
    use crate::session;
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    use kade_protocol::api::session::SessionView;
    use serde_json::json;
    use std::sync::Arc;

    let panes = json!([{"name":"main"}]);
    let mut catalog = session::catalog(TEST_BOOT, 0, &panes);
    let id = session::scene_process("main").block;
    catalog["windows"] = json!([{
        "id":session::MAIN_WINDOW, "is_active":true, "focused_block_id":id,
        "layout":{"name":"Main","automatic_name":true,"blocks":[id],"tree":{"k":"p","i":0}}
    }]);
    let mut snapshot: WorkspaceSnapshot = serde_json::from_value(catalog).expect("scene catalog");
    snapshot.catalog.split_policy = app.settings.config.workspace.split_policy();
    snapshot.catalog.sessions.push(SessionView {
        id: session::test_session("Development"),
        name: "Development".into(),
    });
    app.apply_catalog(&Arc::new(snapshot.into()), cx);
}

/// A handle to the active desktop. Drop it before the next independent scene.
#[derive(Clone)]
pub struct Driver {
    desktop: Entity<Desktop>,
}

impl Workspace {
    /// Capture the active desktop for event delivery and observation.
    #[must_use]
    pub fn driver(&self, cx: &App) -> Driver {
        Driver {
            desktop: self.active(cx),
        }
    }
}

impl Driver {
    /// Return the visible part of a row in the active tab or activity list.
    #[cfg(feature = "visual-tests")]
    #[must_use]
    pub fn sidebar_row(&self, index: usize, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
        let hosts = self.desktop.read(cx).machines.host_state(cx)?;
        let scroll = if let Some(activity) = &hosts.activity_scroll {
            activity
        } else {
            if index >= hosts.tab_scroll.children_count().saturating_sub(1) {
                return None;
            }
            &hosts.tab_scroll
        };
        let mut bounds = scroll.bounds_for_item(index)?;
        bounds.origin += scroll.offset();
        let clip = scroll.bounds();
        bounds.intersects(&clip).then(|| bounds.intersect(&clip))
    }

    /// Simulate a platform preedit callback. An empty string clears the marked text.
    #[cfg(feature = "visual-tests")]
    pub fn mark_text(&self, pane: PaneId, text: &str, window: &mut Window, cx: &mut App) {
        use crate::blocks::terminal::ime::Handler;
        use gpui::InputHandler as _;

        let mut handler = Handler {
            app: self.desktop.downgrade(),
            pane,
            cursor: None,
        };
        handler.replace_and_mark_text_in_range(None, text, None, window, cx);
    }

    /// Run a built-in command through the same availability check as the palette.
    pub fn command(&self, action: Builtin, window: &Window, cx: &mut App) {
        self.desktop
            .update(cx, |app, cx| app.run(&action.into(), window, cx));
    }
}
