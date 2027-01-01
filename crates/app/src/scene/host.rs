//! Deliver terminal events on either side of the desktop's bounded event queue.

use super::{Driver, GridSize};
use crate::session::{Event, PaneEvent, SceneViewer, Viewer, scene_process};
use anyhow::{Result, anyhow};
use async_channel::Sender;
use gpui::{App, ClipboardItem};
use kade_client::session::structure::Reply;
use kade_client::workspace::CatalogEdit;
use kade_client::{PaneBinding, PaneId};
use kade_protocol::api::activity::PaneActivity;
use kade_protocol::api::block::TerminalResource;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::{WindowFocus, WindowView};
use kade_protocol::terminal::ProgramStatus;
pub use kade_protocol::terminal::{Event as TerminalEvent, Input};
use std::cell::RefCell;
use std::sync::Arc;

/// Host replies accepted by a local scene.
pub enum HostEvent {
    /// Start accepting input for a raw PTY.
    Ready,
    /// Deliver decoded output, a host resize, a replay, or a control update.
    Terminal(TerminalEvent),
    /// Interrupt the current input stream before a replay.
    Reconnecting,
}

impl HostEvent {
    fn into_event(self, viewer: Viewer) -> Event {
        let event = match self {
            Self::Ready => TerminalEvent::Resumed,
            Self::Terminal(event) => event,
            Self::Reconnecting => return Event::Pane(viewer, PaneEvent::Reconnecting),
        };
        Event::Pane(
            viewer,
            PaneEvent::Terminal {
                generation: 1,
                event,
            },
        )
    }
}

#[derive(Default)]
pub(crate) struct Services {
    clipboard: RefCell<Option<String>>,
    pub(crate) paints: super::Paints,
    pub(crate) edit: Option<CatalogEdit>,
    delay_catalog: bool,
}

impl Services {
    #[cfg(all(test, feature = "visual-tests", debug_assertions))]
    pub(crate) fn without_catalog() -> Self {
        Self {
            delay_catalog: true,
            ..Self::default()
        }
    }

    pub(crate) const fn connects_immediately(&self) -> bool {
        !self.delay_catalog
    }

    pub(crate) fn read_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard
            .borrow()
            .clone()
            .map(ClipboardItem::new_string)
    }

    pub(crate) fn write_clipboard(&self, text: String) {
        *self.clipboard.borrow_mut() = Some(text);
    }
}

/// One pane's sender on the desktop's bounded host event channel.
pub struct HostStream {
    pane: PaneId,
    viewer: Viewer,
    events: Sender<Event>,
}

impl HostStream {
    /// Wait for channel capacity on a producer task without blocking the foreground.
    ///
    /// # Errors
    /// Returns an error when the desktop receiver has gone away.
    pub async fn send(&self, event: HostEvent) -> Result<()> {
        self.events
            .send(event.into_event(self.viewer.clone()))
            .await
            .map_err(|_| anyhow!("desktop closed for pane {:?}", self.pane))
    }
}

impl Driver {
    /// Announce all of the window's tabs in the scene's Development session.
    ///
    /// # Errors
    /// Fails if the scene is offline.
    pub fn publish_tabs(&self, cx: &mut App) -> Result<()> {
        self.catalog_update(true, cx)
    }

    /// Confirm the current layout without changing session membership.
    ///
    /// # Errors
    /// Fails if the scene is offline.
    pub fn confirm_layout(&self, cx: &mut App) -> Result<()> {
        self.catalog_update(false, cx)
    }

    fn catalog_update(&self, group: bool, cx: &mut App) -> Result<()> {
        self.desktop.update(cx, |app, cx| {
            let mut catalog = app
                .workspace
                .catalog()
                .live()
                .ok_or_else(|| anyhow!("offline scene"))?
                .clone();
            catalog.version.revision += 1;
            catalog.terminals.clear();
            let group_session = group.then(|| catalog.sessions[0].id);
            let active_session = group_session.or_else(|| app.workspace.tabs().current().session);
            let mut tabs = Vec::new();
            for index in 0..app.workspace.tabs().len() {
                let id = app.workspace.tabs()[index].id;
                let session = group_session.or_else(|| app.workspace.tabs()[index].session);
                let layout = &app.workspace.tabs()[index].layout;
                let Some(focus) = layout.focused() else {
                    continue;
                };
                let tab = app.workspace.shared_layout(index);
                for name in &tab.blocks {
                    let process = scene_process(name);
                    catalog.terminals.push(TerminalResource {
                        name: name.clone(),
                        block_id: process.block,
                        process_id: process.process,
                        label: None,
                        session,
                    });
                }
                let process = scene_process(&app.workspace.panes()[&focus].resource);
                let block = process.block;
                let entry = WindowView {
                    focus: WindowFocus {
                        focused_block_id: block,
                        is_active: if session == active_session {
                            index == app.workspace.tabs().active()
                        } else {
                            app.workspace
                                .catalog()
                                .tab(id)
                                .is_some_and(|tab| tab.focus.is_active)
                        },
                        zoomed_block_id: layout.zoomed().then_some(block),
                    },
                    id,
                    layout: tab.map_blocks(|name| scene_process(&name).block),
                    session,
                };
                if let Some(request) = app.workspace.catalog().write_in_flight(id).cloned() {
                    app.update_event(
                        Event::Structure(Reply::Registered {
                            terminal: PaneBinding {
                                pane: focus,
                                process,
                            },
                            request,
                            entry: entry.clone(),
                            version: catalog.version,
                        }),
                        cx,
                    );
                }
                tabs.push(entry);
            }
            app.apply_catalog(
                &Arc::new(
                    WorkspaceSnapshot {
                        catalog,
                        windows: tabs,
                    }
                    .into(),
                ),
                cx,
            );
            cx.notify();
            Ok(())
        })
    }

    /// Send the catalog that results from the last requested tab move.
    ///
    /// # Errors
    /// Fails if no valid move was submitted to a live host.
    pub fn confirm_move(&self, cx: &mut App) -> Result<()> {
        self.desktop.update(cx, |app, cx| {
            let mut catalog = app
                .workspace
                .catalog()
                .live()
                .ok_or_else(|| anyhow!("offline scene"))?
                .clone();
            let mut tabs = app.workspace.catalog().tabs().to_vec();
            anyhow::ensure!(
                app.workspace.take_scene_move(&mut tabs),
                "missing or invalid tab move"
            );
            catalog.version.revision += 1;
            app.apply_catalog(
                &Arc::new(
                    WorkspaceSnapshot {
                        catalog,
                        windows: tabs,
                    }
                    .into(),
                ),
                cx,
            );
            cx.notify();
            Ok(())
        })
    }

    /// Publish a complete host report independently of terminal output.
    ///
    /// # Errors
    /// Fails if a pane or the host is gone.
    pub fn activity(&self, programs: &[(PaneId, &ProgramStatus)], cx: &mut App) -> Result<()> {
        self.desktop.update(cx, |app, cx| {
            let catalog = app
                .workspace
                .catalog()
                .live()
                .ok_or_else(|| anyhow!("offline scene"))?;
            let mut rows = Vec::new();
            for &(pane, status) in programs {
                let name = &app
                    .workspace
                    .panes()
                    .get(&pane)
                    .ok_or_else(|| anyhow!("unknown pane"))?
                    .resource;
                let session = catalog.sessions.first();
                rows.push(PaneActivity {
                    session_id: session.map(|s| s.id),
                    session: session.map(|s| s.name.clone()),
                    address: scene_process(name),
                    pane: name.clone(),
                    title: name.clone(),
                    tab: None,
                    program: status.heading().map(str::to_owned),
                    program_name: status.program_name(),
                    activity: status.activity(),
                    summary: status.activity_detail(),
                });
            }
            let activity =
                app.workspace
                    .host_activity()
                    .report(catalog, rows, cx.background_executor().now());
            app.workspace.record_host_activity(activity);
            cx.notify();
            Ok(())
        })
    }

    /// Create a sender that can move to the same background executor as a host reader.
    ///
    /// # Errors
    /// Returns an error if the pane has already closed.
    pub fn source(&self, pane: PaneId, cx: &App) -> Result<HostStream> {
        let app = self.desktop.read(cx);
        let viewer = app
            .workspace
            .panes()
            .get(&pane)
            .and_then(|pane| pane.tx.as_ref())
            .ok_or_else(|| anyhow!("no viewer for pane {pane:?}"))?
            .viewer();

        Ok(HostStream {
            pane,
            viewer,
            events: app.workspace.scene_event_sender(),
        })
    }

    /// Apply a decoded host reply immediately. Useful for selecting the exact frame.
    ///
    /// # Errors
    /// Returns an error if the pane is no longer attached.
    pub fn apply(&self, pane: PaneId, event: HostEvent, cx: &mut App) -> Result<()> {
        let source = self.source(pane, cx)?;
        self.desktop.update(cx, |app, cx| {
            app.update_event(event.into_event(source.viewer), cx);
            cx.notify();
            Ok(())
        })
    }

    /// Submit a decoded reply through the production queue and batch scheduler.
    ///
    /// # Errors
    /// Returns an error for an unknown pane or a full or closed event channel.
    pub fn enqueue(&self, pane: PaneId, event: HostEvent, cx: &App) -> Result<()> {
        let source = self.source(pane, cx)?;
        source
            .events
            .try_send(event.into_event(source.viewer))
            .map_err(|error| anyhow!("pane {pane:?}: {error}"))
    }

    /// Consume the PTY size sent to the managed launch worker, if admitted.
    pub fn take_launch_size(&self, pane: PaneId, cx: &App) -> Option<GridSize> {
        self.desktop
            .read(cx)
            .workspace
            .panes()
            .get(&pane)?
            .scene_viewer
            .as_ref()?
            .take_launch_size()
    }

    /// Consume the viewer's queued input, including the latest coalesced resize.
    ///
    /// # Errors
    /// Returns an error for an unknown pane or a window outside the scene.
    pub fn drain(&self, pane: PaneId, cx: &App) -> Result<Vec<Input>> {
        use anyhow::Context as _;

        let app = self.desktop.read(cx);
        app.workspace
            .panes()
            .get(&pane)
            .and_then(|pane| pane.tx.as_ref().and(pane.scene_viewer.as_ref()))
            .map(SceneViewer::drain)
            .context("no input stream for this pane")
    }
}
