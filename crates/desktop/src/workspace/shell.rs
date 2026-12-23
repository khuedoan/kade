use super::grid::{CursorBlink, ScrollBar};
use crate::blocks::terminal::Emulator;
use crate::resume::{TabMarks, ViewPreferences};
#[cfg(feature = "scene")]
use crate::session;
use crate::settings::Settings;
use crate::window::{CONNECT_NOTICE_DELAY, Desktop};
use crate::workspace::{View, WorkspaceView};
use gpui::{App, Size, Window};
use kade_client::PaneId;
use kade_client::hub::checkpoint::{Checkpoint, TabState};
use kade_client::terminal::ScreenStatus as Status;
use kade_client::terminal::viewer::ViewerPlan;
use kade_protocol::{ProcessRef, terminal};
use std::collections::BTreeSet;
use std::time::Instant;

impl WorkspaceView {
    fn tab_states(&self) -> impl Iterator<Item = TabState> {
        let loaded: BTreeSet<_> = self.tabs.iter().map(|tab| tab.id).collect();
        self.displayed_tabs().filter_map(move |tab| {
            let id = tab.id;
            let TabMarks { muted, unread } = self.marks(id);
            (muted || unread || loaded.contains(&id)).then_some(TabState { id, muted, unread })
        })
    }

    pub(crate) fn save(&self) {
        if self.is_selected_view()
            && let Some(writer) = &self.shared.writer
        {
            writer.save(
                &self.catalog,
                self.tab_states(),
                self.tabs.current().id,
                self.preferences.clone(),
            );
        }
    }

    pub(super) fn start_viewer(&mut self, settings: &Settings, id: PaneId, launch: ViewerPlan) {
        let pane = self
            .panes
            .get_mut(&id)
            .expect("pane registered before viewing");
        let tx = match &self.view {
            #[cfg(feature = "scene")]
            View::Scene(_) => {
                let (input, driver) = session::SceneViewer::new(id, &pane.resource, launch);
                pane.scene_viewer = Some(driver);
                Some(input)
            }
            View::Window | View::OpeningTab(_) => {
                let events = self.events.clone();
                self.catalog.attach(
                    &self.host,
                    id,
                    pane.resource.clone(),
                    launch,
                    move |message| events.send_blocking(message.into()).is_ok(),
                )
            }
        };
        let Some(tx) = tx else { return };
        pane.terminal.get_or_insert_with(|| {
            let colors = settings.terminal_colors().clone();
            Box::new(
                Emulator::try_new(settings.terminal_metrics.clone(), colors)
                    .expect("initialize libghostty-vt"),
            )
        });
        pane.status = Status::Connecting;
        pane.connect_notice_at = Instant::now() + CONNECT_NOTICE_DELAY;
        pane.reported_activity = None;
        pane.tx = Some(tx);
    }
}
