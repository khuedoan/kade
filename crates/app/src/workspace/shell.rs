use super::grid::{CursorBlink, ScrollBar};
use crate::blocks::terminal::Emulator;
use crate::blocks::terminal::pane::Pane;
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
use kade_protocol::api::window::SplitDirection;
use kade_protocol::{ProcessRef, terminal};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Instant;

impl Desktop {
    pub(crate) fn add_terminal(
        &mut self,
        direction: impl Into<SplitDirection>,
        floating: Option<(i32, i32)>,
    ) {
        match self.workspace.split_terminal(
            &self.settings,
            &mut self.input,
            &mut self.overlay,
            direction.into(),
            floating,
        ) {
            Ok(Some(submission)) => self.start_submission(submission),
            Ok(None) => (),
            Err(error) => self.feedback.defer(error.to_string()),
        }
    }

    pub(crate) fn split_pane(&mut self, direction: SplitDirection, w: &Window, cx: &App) {
        let direction = if matches!(direction, SplitDirection::BestFit) {
            let (width, height) = self.dims(w, cx);
            self.workspace
                .best_fit_axis(&self.settings, &self.sidebar, width, height)
                .into()
        } else {
            direction
        };

        self.add_terminal(direction, None);
    }
}

impl WorkspaceView {
    pub(crate) fn can_split(&self) -> bool {
        let layout = self.layout();
        self.catalog.connected()
            && (self.active_editor().is_some() || self.split_target().is_some())
            && !layout.is_empty()
            && (!layout.focused_is_floating() || layout.has_room_for_float())
    }

    fn tab_states(&self) -> impl Iterator<Item = TabState> {
        let loaded: BTreeSet<_> = self.tabs.iter().map(|tab| tab.id).collect();
        self.displayed_tabs().filter_map(move |tab| {
            let id = tab.id;
            let TabMarks { muted, unread } = self.marks(id);
            (muted || unread || loaded.contains(&id)).then_some(TabState { id, muted, unread })
        })
    }

    pub(crate) fn checkpoint(&self) -> Option<Checkpoint<ViewPreferences>> {
        Checkpoint::capture(
            &self.catalog,
            self.tab_states(),
            self.tabs.current().id,
            self.preferences.clone(),
        )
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

    pub(crate) fn attached_pane(&self, resource: &str) -> Option<PaneId> {
        self.blocks
            .terminals
            .iter()
            .find_map(|(&id, pane)| (pane.resource == resource).then_some(id))
    }

    pub(super) fn allocate_pane_id(&mut self) -> PaneId {
        self.pane_ids.next().expect("local pane ID space exhausted")
    }

    pub(super) fn start_pane(
        &mut self,
        settings: &Settings,
        id: PaneId,
        name: String,
        title: String,
        launch: ViewerPlan,
    ) {
        self.insert_pane(id, name, title, None);
        self.start_viewer(settings, id, launch);
    }

    #[cfg_attr(
        not(feature = "scene"),
        expect(
            unused_variables,
            reason = "Only a simulated viewer starts immediately"
        )
    )]
    pub(super) fn add_known_pane(
        &mut self,
        settings: &Settings,
        name: String,
        title: String,
        process: ProcessRef,
    ) -> PaneId {
        let id = self.allocate_pane_id();
        self.insert_pane(id, name, title, Some(process));
        #[cfg(feature = "scene")]
        if !self.view.native_io() {
            self.start_viewer(settings, id, ViewerPlan::observed(process));
        }
        id
    }

    fn insert_pane(
        &mut self,
        id: PaneId,
        name: String,
        title: String,
        process: Option<ProcessRef>,
    ) {
        let title = if title == name {
            terminal::pane_display_name(&name, None).into_owned()
        } else {
            title
        };

        self.blocks.insert(
            id,
            super::Content::Terminal(Pane {
                terminal_bounds: Rc::default(),
                terminal_insets: Size::default(),
                minimum_title_width: 0.,

                title,
                resource: name,
                process,
                reported_activity: None,
                activity_detail: String::new(),
                private_input: false,

                terminal: None,
                blink: CursorBlink::default(),
                scrollbar: ScrollBar::default(),
                tx: None,
                #[cfg(feature = "scene")]
                scene_viewer: None,
                status: Status::Dormant,
                connect_notice_at: Instant::now() + CONNECT_NOTICE_DELAY,

                input_paused: false,
                control: None,
                claim_key: *uuid::Uuid::new_v4().as_bytes(),
            }),
        );
    }

    pub(super) fn start_viewer(&mut self, settings: &Settings, id: PaneId, launch: ViewerPlan) {
        let pane = self
            .blocks
            .terminals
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

impl WorkspaceView {
    pub(crate) fn update_colors(&mut self, settings: &Settings) {
        let colors = settings.terminal_colors();

        for pane in self.blocks.terminals.values_mut() {
            if let Some(terminal) = pane.screen_mut()
                && terminal.set_colors(colors).is_err()
            {
                tracing::warn!("Cannot update terminal colors");
            }
        }
    }
}
