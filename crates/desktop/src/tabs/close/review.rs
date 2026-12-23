use super::CloseRequest;
use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{
    App, Context, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent, Role, ScrollHandle,
    SharedString, Stateful, Window, div, px, rgb, rgba,
};
use kade_config::CloseConfirmation;
use kade_protocol::{ProcessRef, WindowId};

struct CloseSelection {
    owner: HostViewId,
    request: CloseRequest,
}

pub(crate) struct CloseReview {
    selection: CloseSelection,
    label: String,
    programs: Vec<Program>,
    cancel: FocusHandle,
    confirm: FocusHandle,
    scroll: ScrollHandle,
}

struct Program {
    name: String,
    pane: Option<(PaneLink, FocusHandle)>,
}

#[derive(Clone, Copy)]
struct PaneLink {
    tab: WindowId,
    process: ProcessRef,
}

#[derive(Clone, Copy)]
enum Choice {
    Cancel,
    Confirm,
    GoTo(PaneLink),
}

impl Desktop {
    pub(crate) fn request_close(&mut self, request: CloseRequest, cx: &mut Context<Self>) -> bool {
        let programs = self.close_programs(&request, cx);
        let selection = CloseSelection {
            owner: HostViewId::current(cx),
            request,
        };
        self.review_or_close(selection, None, programs, cx)
    }

    pub(crate) fn request_other_close(
        &mut self,
        host: HostViewId,
        select: impl FnOnce(&Self) -> Option<CloseRequest>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut target = None;
        self.for_each_labeled_host(cx, |view, id, label, _| {
            if id == host {
                target = Some((view, label));
            }
        });
        let Some((owner, label)) = target else {
            self.feedback
                .show("The selected machine is no longer open.", cx);
            return false;
        };
        let Some(request) = select(owner) else {
            self.feedback
                .show("The selection changed. Review it again.", cx);
            return false;
        };
        let programs = owner.close_programs(&request, cx);
        self.review_or_close(
            CloseSelection {
                owner: host,
                request,
            },
            Some(label),
            programs,
            cx,
        )
    }

    fn close_programs(&self, request: &CloseRequest, cx: &App) -> Option<Vec<Program>> {
        let mode = self.settings.config.workspace.close_confirmation;
        if mode == CloseConfirmation::Never {
            return None;
        }

        let mut programs = Vec::new();
        request.each_process(|process| {
            let activity = self.workspace.host_activity();
            let Some(job) = activity
                .metadata(process)
                .and_then(|entry| entry.foreground.as_ref())
            else {
                return;
            };
            if is_shell(&job.name) {
                return;
            }

            let pane = self.workspace.catalog().owner(process.block).map(|tab| {
                (
                    PaneLink {
                        tab: tab.id,
                        process,
                    },
                    cx.focus_handle(),
                )
            });
            programs.push(Program {
                name: job.name.clone(),
                pane,
            });
        });

        (mode == CloseConfirmation::Always || !programs.is_empty()).then_some(programs)
    }

    fn review_or_close(
        &mut self,
        selection: CloseSelection,
        machine: Option<String>,
        programs: Option<Vec<Program>>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlay.close_review.is_some() {
            return false;
        }
        let Some(programs) = programs else {
            return self.finish_requested_close(selection, cx);
        };
        self.input.cancel_startup_input();
        self.cancel_pane_drag();
        let name = &selection.request.name;
        let label = machine.map_or_else(|| name.clone(), |host| format!("{host} · {name}"));
        self.overlay.close_review = Some(CloseReview {
            selection,
            label,
            programs,
            cancel: cx.focus_handle(),
            confirm: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        });
        cx.notify();
        true
    }

    fn finish_requested_close(
        &mut self,
        selection: CloseSelection,
        cx: &mut Context<Self>,
    ) -> bool {
        let CloseSelection { owner, request } = selection;
        let result = if owner == HostViewId::current(cx) {
            self.apply_close(request)
        } else if let Some(view) = self.machines.host_view(owner, cx) {
            view.update(cx, |app, cx| {
                let result = app.apply_close(request);
                cx.notify();
                result
            })
        } else {
            Err(anyhow::anyhow!("The selected machine is no longer open."))
        };
        if let Err(error) = result {
            self.feedback
                .show(format!("Cannot close selection. {error}"), cx);
            return false;
        }
        self.overlay.tab_overview = None;
        cx.notify();
        true
    }
}

impl CloseReview {
    fn controls(&self) -> impl Iterator<Item = (&FocusHandle, Choice, Option<usize>)> {
        self.programs
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let (pane, focus) = row.pane.as_ref()?;
                Some((focus, Choice::GoTo(*pane), Some(index)))
            })
            .chain([
                (&self.cancel, Choice::Cancel, None),
                (&self.confirm, Choice::Confirm, None),
            ])
    }

    fn step_focus(&self, backward: bool, w: &mut Window, cx: &mut Context<Desktop>) {
        let controls: Vec<_> = self.controls().collect();
        let selected = controls
            .iter()
            .position(|(focus, _, _)| focus.is_focused(w));
        let next = selected.map_or(controls.len() - 2, |index| {
            if backward {
                (index + controls.len() - 1) % controls.len()
            } else {
                (index + 1) % controls.len()
            }
        });

        let (focus, _, row) = controls[next];
        if let Some(row) = row {
            self.scroll.scroll_to_item(row);
        }
        focus.focus(w, cx);
    }
}

fn control(
    ui: Ui,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    confirm: bool,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .track_focus(focus)
        .role(Role::Button)
        .aria_label(label.clone())
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .h(px(30.))
        .px_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(ui.edge))
        .bg(rgb(if confirm { ui.selection } else { ui.canvas }))
        .hover(|button| button.bg(rgb(ui.selection)))
        .focus(|button| button.border_color(rgb(ui.focus)))
        .child(label)
}

fn is_shell(name: &str) -> bool {
    const SHELLS: &[&str] = &[
        "sh", "bash", "dash", "zsh", "fish", "ksh", "mksh", "tcsh", "csh", "ash", "nu", "elvish",
        "xonsh", "pwsh",
    ];
    SHELLS.iter().any(|shell| name.eq_ignore_ascii_case(shell))
}
