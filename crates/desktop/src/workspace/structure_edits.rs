//! Apply ordered structure changes to the workspace and its input.

use super::hosted_tabs::LayoutFocus;
use super::tab_ownership::{PrunedTerminal, TerminalRemoval};
use crate::components::feedback::ErrorDisplay;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::PaneId;
use kade_client::session::demand::{Request, ViewTerminal};
use kade_client::session::structure::{
    Change, Focus, LaunchTarget, PaneClose, ReadyEdit, Rejection, Resolution, StructureRequest,
    Submission,
};
use kade_client::terminal::ScreenStatus as Status;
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
        let (Some(window), Some(focused)) = (self.split_target(), self.layout().focused()) else {
            return Ok(None);
        };
        let Some(anchor) = self
            .layout()
            .nearest(focused, |id| self.blocks.terminals.contains_key(&id))
        else {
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
        input.leave_pane(self, overlay, Some(focused));

        let policy = self.split_policy(settings);
        self.layout_mut().insert_pane(id, placement, policy);
        self.layout_mut().place_split(focused, bounds);
        self.save();
        Ok(Some(submission))
    }

    fn selection(&self) -> Focus {
        let layout = self.layout();
        layout
            .focused()
            .and_then(|id| self.blocks.terminals.get(&id)?.process)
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

    fn finish_structure(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        resolution: Resolution,
    ) -> StructureEffects {
        if let Some((pane, request)) = resolution.rejected_split() {
            let presentation = self.reject_launch(settings, input, overlay, pane, Some(request));
            return StructureEffects {
                presentation,
                notice: resolution.result.map(|_| None),
                next: resolution.next,
            };
        }

        let rejected_close = resolution.rejected_close();
        let Resolution {
            window,
            reconcile,
            result,
            next,
            ..
        } = resolution;
        let current = self.tabs.current().id == window;
        let notice = match result {
            Ok(Change::Registered { entry, terminal }) => {
                self.register_host_tab(&entry, terminal);
                Ok(None)
            }
            Ok(Change::Updated) => Ok(None),
            Ok(Change::Closed(closed)) => Ok(closed.expires_in),
            Err(error) => {
                if current && rejected_close {
                    self.interrupt_close_input(input);
                }
                Err(error)
            }
        };

        let changed = reconcile
            && self.restore_layout(settings, input, overlay, window, LayoutFocus::FollowHost);
        if changed {
            self.save();
        }
        let selection = if current && reconcile {
            SelectionEffect::FollowCatalog
        } else {
            SelectionEffect::Keep
        };

        StructureEffects {
            presentation: Presentation {
                cancel_drag: current && changed,
                selection,
            },
            notice,
            next,
        }
    }

    fn reject_launch(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        id: PaneId,
        attempt: Option<&StructureRequest>,
    ) -> Presentation {
        let window = attempt
            .map(StructureRequest::tab)
            .or_else(|| self.tabs.containing(id).map(|index| self.tabs[index].id));
        let removed = self.retire_failed_viewer(settings, input, overlay, id, attempt);
        let lost_focus = removed.as_ref().is_some_and(|removed| removed.was_focused);
        let focus = if lost_focus {
            LayoutFocus::FollowHost
        } else {
            LayoutFocus::Preserve
        };
        let changed = self.catalog.connected()
            && window
                .is_some_and(|window| self.restore_layout(settings, input, overlay, window, focus));
        if changed || removed.is_some() {
            self.save();
        }

        let selection = match removed.and_then(|removed| removed.selected) {
            Some(tab) => SelectionEffect::RestoreTab(tab),
            None if lost_focus => SelectionEffect::RestoreTerminal,
            None => SelectionEffect::Keep,
        };
        Presentation {
            cancel_drag: lost_focus || changed && window == Some(self.tabs.current().id),
            selection,
        }
    }

    fn retire_failed_viewer(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        overlay: &mut Overlay,
        id: PaneId,
        attempt: Option<&StructureRequest>,
    ) -> Option<PrunedTerminal> {
        let pane = self.blocks.terminals.get(&id)?;
        if let Some(plan) = attempt.and_then(|request| {
            let moved = request.split_pane() == Some(id)
                && self.catalog.live_epoch() == Some(request.epoch())
                && self.tabs.containing(id).is_some_and(|index| {
                    let destination = self.tabs[index].id;
                    destination != request.tab()
                        && self
                            .catalog
                            .containing(&pane.resource)
                            .is_some_and(|owner| owner.id == destination)
                });
            if moved {
                return self.catalog.viewer_plan(
                    ViewTerminal {
                        name: &pane.resource,
                        process: pane.process,
                        status: &Status::Disconnected,
                    },
                    Request::Resume,
                );
            }

            self.catalog
                .recover_viewer(request, &pane.resource, pane.process)
        }) {
            self.interrupt_pane(input, id, Status::Disconnected);
            self.start_viewer(settings, id, plan);
            return None;
        }

        if pane.process.is_some() && self.catalog.process(&pane.resource) == pane.process {
            return None;
        }

        self.remove_terminal(input, overlay, id, TerminalRemoval::LaunchFailed)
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
    pub(crate) fn layout_edited(&mut self, result: Resolution, cx: &mut Context<Self>) {
        let effects = self.workspace.finish_structure(
            &self.settings,
            &mut self.input,
            &mut self.overlay,
            result,
        );
        match effects.notice {
            Ok(expires_in) => Self::schedule_undo_expiry(expires_in, cx),
            Err(error) => self.show_host_error(format!("{error:#}"), ErrorDisplay::Notice, cx),
        }
        self.apply_structure_presentation(effects.presentation, cx);
        if let Some(next) = effects.next {
            self.start_edit(next);
        }
    }

    pub(crate) fn launch_failed(
        &mut self,
        id: PaneId,
        attempt: Option<&StructureRequest>,
        cx: &Context<Self>,
    ) {
        let presentation = self.workspace.reject_launch(
            &self.settings,
            &mut self.input,
            &mut self.overlay,
            id,
            attempt,
        );
        self.apply_structure_presentation(presentation, cx);
    }

    fn apply_structure_presentation(&mut self, change: Presentation, cx: &Context<Self>) {
        if change.cancel_drag {
            self.cancel_pane_drag();
        }
        match change.selection {
            SelectionEffect::Keep => {}
            SelectionEffect::FollowCatalog => {
                self.follow_selection(self.workspace.current_session(), cx);
            }
            SelectionEffect::RestoreTab(tab) => self.show_tab(tab, cx),
            SelectionEffect::RestoreTerminal => {
                self.workspace
                    .send_terminal_focus(&self.settings, &self.machines, cx);
            }
        }
    }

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
            |anchor| self.workspace.blocks.terminals.get(&anchor)?.process,
        );
        if let Dispatch::Worker(work) = dispatch {
            self.workspace.start(work);
        }
    }

    pub(crate) fn submit_pane_close(
        &mut self,
        tab: WindowId,
        items: Vec<PaneClose>,
    ) -> Result<(), Rejection> {
        let submission = self.workspace.catalog.close_panes(tab, items)?;
        self.start_submission(submission);
        Ok(())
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

#[cfg(test)]
#[cfg(feature = "visual-tests")]
#[gpui::test]
fn a_removed_pane_still_releases_its_launch_turn(cx: &mut gpui::TestAppContext) {
    use crate::{scene, session};
    use gpui::{px, size};
    use kade_client::session::structure::Reply;
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    use kade_protocol::api::window::SplitDirection;
    use kade_protocol::terminal::Geometry;
    use serde_json::json;
    use std::sync::Arc;

    cx.update(scene::prepare);
    let root = cx.open_window(size(px(1100.), px(720.)), scene::new);
    cx.update(|cx| {
        let app = root.read(cx).unwrap().active(cx);
        app.update(cx, |app, _| {
            let id = session::test_tab("missing");
            let mut data = session::catalog(session::TEST_BOOT, 1, &json!([{"name": "main"}]));
            let block = session::scene_process("main").block;
            data["windows"] = json!([{"id": id, "is_active":true, "focused_block_id":block,
            "layout":{"name":"Main", "blocks":[block], "tree":{"k":"p","i":0}}}]);
            let snapshot: WorkspaceSnapshot = serde_json::from_value(data).unwrap();
            app.workspace.catalog.disconnect();
            app.workspace
                .catalog
                .update(&Arc::new(snapshot.into()))
                .unwrap();
            let anchor = app.workspace.allocate_pane_id();
            let pane = app.workspace.allocate_pane_id();
            let target = LaunchTarget::Split {
                anchor,
                direction: SplitDirection::Right,
                bounds: None,
            };
            let AdmittedLaunch { worker, submission } =
                app.workspace.catalog.launch_pane(id, pane, target).unwrap();
            let Submission::Send(ready) = submission else {
                panic!("expected launch turn");
            };
            let request = ready.request().clone();
            app.start_edit(ready);
            assert_eq!(worker.take_grid(), Some(Geometry::INITIAL.into()));
            let reply = Reply::Edited(request, Err(kade_client::Error::Canceled("Test")));
            assert!(app.workspace.catalog.complete(reply).is_some());
            assert!(!app.workspace.catalog.pending_write(id));
        });
    });
}
