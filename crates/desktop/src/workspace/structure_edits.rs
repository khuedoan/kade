//! Apply ordered structure changes to the workspace and its input.

use super::hosted_tabs::LayoutFocus;
use super::tab_ownership::{PrunedTerminal, TerminalRemoval};
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use kade_client::PaneId;
use kade_client::session::structure::{
    Change, Focus, LaunchTarget, PaneClose, ReadyEdit, Rejection, Resolution, StructureRequest,
    Submission,
};
use kade_client::terminal::viewer::ViewerPlan;
use kade_client::workspace::AdmittedLaunch;
use kade_client::workspace::work::Dispatch;
use kade_protocol::WindowId;
use kade_protocol::api::window::{LayoutEdit, SplitDirection, SplitPlacement, WindowView};
use std::borrow::Cow;
use std::time::Duration;

struct StructureEffects {
    presentation: Presentation,
    notice: kade_client::Result<Option<Duration>>,
    next: Option<ReadyEdit>,
}

#[derive(Clone, Copy)]
struct Presentation {
    cancel_drag: bool,
    selection: SelectionEffect,
}

#[derive(Clone, Copy)]
enum SelectionEffect {
    Keep,
    FollowCatalog,
    RestoreTab(usize),
    RestoreTerminal,
}

impl WorkspaceView {
    pub(super) fn admit_launch(
        &mut self,
        window: WindowId,
        target: LaunchTarget<PaneId>,
    ) -> Result<(PaneId, AdmittedLaunch), Rejection> {
        let pane = self.allocate_pane_id();
        let launch = self.catalog.launch_pane(window, pane, target)?;
        Ok((pane, launch))
    }

    pub(crate) fn split_target(&self) -> Option<WindowId> {
        let id = self.tabs.current().id;
        self.catalog.accepts_split(id).then_some(id)
    }

    pub(super) fn split_terminal(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        direction: SplitDirection,
        floating: Option<(i32, i32)>,
    ) -> Result<Option<Submission>, Rejection> {
        let (Some(window), Some(anchor)) = (self.split_target(), self.layout().focused()) else {
            return Ok(None);
        };
        let bounds =
            floating.map(|(width, height)| self.layout().next_floating_bounds(width, height));
        let launch = LaunchTarget::Split {
            anchor,
            direction,
            bounds,
        };
        let (id, AdmittedLaunch { worker, submission }) = self.admit_launch(window, launch)?;

        let placement = direction
            .placement()
            .unwrap_or_else(|| SplitPlacement::After(self.layout().next_split_axis()));
        let name = format!("shell-{}", uuid::Uuid::new_v4().simple());
        let title = format!("Shell {}", self.layout().pane_ids().len() + 1);
        self.start_pane(settings, id, name, title, ViewerPlan::Managed(worker));
        input.leave_pane(self, overlay, Some(anchor));

        let policy = self.split_policy(settings);
        self.layout_mut().insert_pane(id, placement, policy);
        self.layout_mut().place_split(anchor, bounds);
        self.save();
        Ok(Some(submission))
    }

    fn selection(&self) -> Focus {
        let layout = self.layout();
        layout
            .focused()
            .and_then(|id| self.panes.get(&id)?.process)
            .map_or(Focus::Window, |process| {
                if layout.zoomed() {
                    Focus::Zoom(process)
                } else {
                    Focus::Block(process)
                }
            })
    }

    fn select(&mut self, focus: Focus) -> Result<Option<Submission>, Rejection> {
        if !self.view.native_io() || !self.catalog.connected() {
            return Ok(None);
        }

        self.catalog.select(self.tabs.current().id, focus)
    }

    fn admit_layout(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        id: WindowId,
        layout: LayoutEdit,
    ) -> Result<(Submission, bool), Rejection> {
        let edit = self.catalog.edit_layout(id, layout)?;
        let changed = edit.projected.is_some_and(|entry| {
            self.apply_structure_layout(settings, input, overlay, &entry, LayoutFocus::Preserve)
        });
        Ok((edit.submission, changed && id == self.tabs.current().id))
    }

    fn restore_layout(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        id: WindowId,
        focus: LayoutFocus,
    ) -> bool {
        let entry = self.catalog.visible_tab(id).map(Cow::into_owned);
        entry.is_some_and(|entry| {
            self.apply_structure_layout(settings, input, overlay, &entry, focus)
        })
    }

    fn apply_structure_layout(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        entry: &WindowView,
        focus: LayoutFocus,
    ) -> bool {
        let previous = self.layout().focused();
        let changed = self.apply_hosted_window(settings, entry, focus);
        if changed {
            self.reconcile_layout_focus(input, overlay, previous);
        }

        changed
    }
}

impl Desktop {
    pub(crate) fn start_submission(&self, submission: Submission) {
        if let Submission::Send(ready) = submission {
            self.start_edit(ready);
        }
    }

    fn start_edit(&self, ready: ReadyEdit) {
        let dispatch = self.workspace.catalog.dispatch_structure(
            &self.workspace.host,
            ready,
            |pane| self.launch_grid(pane),
            |anchor| self.workspace.panes.get(&anchor)?.process,
        );
        if let Dispatch::Worker(work) = dispatch {
            self.workspace.start(work);
        }
    }

    pub(crate) fn publish_selection(&mut self) {
        self.publish_focus(self.workspace.selection());
    }

    pub(crate) fn publish_window(&mut self) {
        self.publish_focus(Focus::Window);
    }

    fn publish_focus(&mut self, focus: Focus) {
        match self.workspace.select(focus) {
            Ok(Some(submission)) => self.start_submission(submission),
            Ok(None) => (),
            Err(error) => {
                self.feedback.defer(error.to_string());
                if self.workspace.restore_layout(
                    &self.settings,
                    &mut self.input,
                    &mut self.overlay,
                    self.workspace.tabs.current().id,
                    LayoutFocus::FollowHost,
                ) {
                    self.cancel_pane_drag();
                }
            }
        }
    }

    pub(crate) fn edit_layout(&mut self, id: WindowId, layout: LayoutEdit) -> bool {
        match self.workspace.admit_layout(
            &self.settings,
            &mut self.input,
            &mut self.overlay,
            id,
            layout,
        ) {
            Ok((submission, cancel_drag)) => {
                if cancel_drag {
                    self.cancel_pane_drag();
                }
                self.start_submission(submission);
                true
            }
            Err(rejection) => {
                self.feedback.defer(rejection.to_string());
                false
            }
        }
    }
}
