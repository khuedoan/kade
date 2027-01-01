use super::CloseRequest;
use crate::components::chrome;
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
            self.apply_close(request, cx)
        } else if let Some(view) = self.machines.host_view(owner, cx) {
            view.update(cx, |app, cx| {
                let result = app.apply_close(request, cx);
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

    fn answer_close_review(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.overlay.close_review.take() else {
            return;
        };

        self.focus.focus(w, cx);
        match choice {
            Choice::Cancel => {}
            Choice::Confirm => {
                self.finish_requested_close(review.selection, cx);
            }
            Choice::GoTo(pane) => {
                let CloseSelection { owner, request } = review.selection;
                if !self.focus_in_host(owner, w, cx, |app, cx| {
                    let catalog = app.workspace.catalog();
                    if request.same_run(&app.workspace)
                        && catalog.process_name(pane.process).is_some()
                        && catalog
                            .owner(pane.process.block)
                            .is_some_and(|tab| tab.id == pane.tab)
                        && app.workspace.can_open_tab(pane.tab)
                    {
                        app.overlay.tab_overview = None;
                        app.focus_host_pane(pane.process, cx);
                        true
                    } else {
                        false
                    }
                }) {
                    self.feedback.show("The selected pane changed.", cx);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn close_review_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" if !event.is_held => self.answer_close_review(Choice::Cancel, w, cx),
            "enter" | "space" if !event.is_held && !key.modifiers.modified() => {
                let choice = self.overlay.close_review.as_ref().and_then(|review| {
                    review
                        .controls()
                        .find(|(focus, _, _)| focus.is_focused(w))
                        .map(|(_, choice, _)| choice)
                });
                if let Some(choice) = choice {
                    self.answer_close_review(choice, w, cx);
                }
            }
            "tab" if !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform => {
                if let Some(review) = &self.overlay.close_review {
                    review.step_focus(key.modifiers.shift, w, cx);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn render_close_review(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let review = self.overlay.close_review.as_ref()?;
        if !review.controls().any(|(focus, _, _)| focus.is_focused(w)) {
            review.cancel.focus(w, cx);
        }

        let ui = self.settings.ui();
        let button = |id, label, focus, choice| {
            control(ui, id, label, focus, matches!(choice, Choice::Confirm))
                .on_click(cx.listener(move |app, _, w, cx| app.answer_close_review(choice, w, cx)))
        };
        let title = review.selection.request.title();
        let programs = div()
            .id("close-review-programs")
            .min_h_0()
            .max_h(w.viewport_size().height * 0.46)
            .overflow_y_scroll()
            .track_scroll(&review.scroll)
            .children(review.programs.iter().enumerate().map(|(index, program)| {
                div()
                    .min_h(px(36.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().truncate().child(program.name.clone()))
                    .when_some(program.pane.as_ref(), |row, (pane, focus)| {
                        row.child(
                            control(ui, ("close-review-pane", index), "Go to pane", focus, false)
                                .aria_label(format!("Go to {} pane", program.name))
                                .debug_selector(move || format!("close-review-pane-{index}"))
                                .on_click(cx.listener({
                                    let pane = *pane;
                                    move |app, _, w, cx| {
                                        app.answer_close_review(Choice::GoTo(pane), w, cx);
                                    }
                                })),
                        )
                    })
            }));

        let dialog = chrome::dialog(ui, ui.surface)
            .id("close-review")
            .debug_selector(|| "close-review".to_owned())
            .role(Role::Dialog)
            .aria_label(title)
            .w_full()
            .max_w(px(420.))
            .max_h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .text_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .text_color(rgb(ui.muted))
                    .truncate()
                    .child(review.label.clone()),
            )
            .children((!review.programs.is_empty()).then_some(programs))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .mt_1()
                    .child(
                        button(
                            "close-review-cancel",
                            "Cancel",
                            &review.cancel,
                            Choice::Cancel,
                        )
                        .debug_selector(|| "close-review-cancel".to_owned()),
                    )
                    .child(
                        button(
                            "close-review-confirm",
                            "Confirm",
                            &review.confirm,
                            Choice::Confirm,
                        )
                        .debug_selector(|| "close-review-confirm".to_owned()),
                    ),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba((ui.overlay << 8) | 0x99))
                .p_3()
                .flex()
                .items_center()
                .justify_center()
                .child(dialog),
        )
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
