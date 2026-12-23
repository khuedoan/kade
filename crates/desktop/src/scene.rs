//! A desktop rendered with in-memory settings and a local PTY event boundary.
//!
//! Call [`prepare`] once per application, then open a GPUI window with [`new`].
//! Use [`Workspace::driver`] to deliver host replies and inspect Kade's view.
//! Send keyboard and pointer events through GPUI's `Window` as in the application.

mod host;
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
use crate::session::TEST_BOOT;
use crate::window::Desktop;
use gpui::{App, Context, Entity, Window};
pub use kade_config::commands::Builtin;
pub use kade_protocol::terminal::GridSize;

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
