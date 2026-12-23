use crate::actions::{Command, Page, Palette};
use crate::hosts::HostViewId;
use crate::window::Desktop;
use crate::workspace::UndoNotice;
use gpui::{Context, Window};

pub(super) struct Unavailable;

pub(super) fn require<T>(target: Option<T>) -> Result<T, Unavailable> {
    target.ok_or(Unavailable)
}

pub(super) fn ensure(available: bool) -> Result<(), Unavailable> {
    require(available.then_some(()))
}

pub(super) struct Dispatch<'a, 'cx> {
    pub(super) window: &'a Window,
    mode: Mode<'a, 'cx>,
}

enum Mode<'a, 'cx> {
    Check(&'a Desktop),
    Run {
        desktop: &'a mut Desktop,
        cx: &'a mut Context<'cx, Desktop>,
        source: Source,
    },
}

#[derive(Clone, Copy)]
enum Source {
    Desktop,
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionPolicy {
    Workspace,
    WindowOnly,
    KeepPendingPaste,
    ClosePaneList,
    KeepPalette,
    HandlerNotifies,
}

impl Desktop {
    pub(crate) fn can_run(&self, command: &Command, w: &Window) -> bool {
        Dispatch {
            window: w,
            mode: Mode::Check(self),
        }
        .resolve(command)
        .is_ok()
    }

    pub(crate) fn run(&mut self, command: &Command, w: &Window, cx: &mut Context<Self>) {
        self.try_run(command, w, cx);
    }

    pub(crate) fn try_run(
        &mut self,
        command: &Command,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        Dispatch::run(self, command, w, cx, Source::Desktop)
    }

    pub(super) fn try_run_from_host(
        &mut self,
        command: &Command,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        Dispatch::run(self, command, w, cx, Source::Host)
    }
}

impl Dispatch<'_, '_> {
    fn run(
        desktop: &mut Desktop,
        command: &Command,
        w: &Window,
        cx: &mut Context<Desktop>,
        source: Source,
    ) -> bool {
        Dispatch {
            window: w,
            mode: Mode::Run {
                desktop,
                cx,
                source,
            },
        }
        .resolve(command)
        .is_ok()
    }

    pub(super) const fn desktop(&self) -> &Desktop {
        match &self.mode {
            Mode::Check(desktop) => desktop,
            Mode::Run { desktop, .. } => desktop,
        }
    }

    pub(super) fn undo_action(self) -> Result<(), Unavailable> {
        let notice = require(self.desktop().feedback.displayed_undo.clone())?;
        if let Mode::Run { desktop, cx, .. } = self.mode {
            desktop.undo_on_host(&notice, self.window, cx);
        }
        Ok(())
    }

    pub(super) fn show_page(self, page: Page) -> Result<(), Unavailable> {
        self.apply(
            ActionPolicy::Workspace,
            |Desktop {
                 overlay,
                 workspace,
                 input,
                 ..
             },
             _,
             _| {
                overlay.open_palette(workspace, input, Palette::new(page));
            },
        )
    }

    pub(super) fn apply(
        self,
        policy: ActionPolicy,
        effect: impl FnOnce(&mut Desktop, &Window, &mut Context<Desktop>),
    ) -> Result<(), Unavailable> {
        self.try_apply(policy, |app, w, cx| {
            effect(app, w, cx);
            true
        })
    }

    pub(super) fn try_apply(
        self,
        policy: ActionPolicy,
        effect: impl FnOnce(&mut Desktop, &Window, &mut Context<Desktop>) -> bool,
    ) -> Result<(), Unavailable> {
        if let Mode::Run {
            desktop,
            cx,
            source,
        } = self.mode
        {
            desktop.prepare_action(policy, source, self.window, cx);
            let admitted = effect(desktop, self.window, cx);
            if policy != ActionPolicy::HandlerNotifies {
                cx.notify();
            }
            return ensure(admitted);
        }
        Ok(())
    }
}

impl Desktop {
    pub(crate) fn undo_on_host(&mut self, notice: &UndoNotice, w: &Window, cx: &mut Context<Self>) {
        if notice.owner != HostViewId::current(cx) {
            self.prepare_action(ActionPolicy::Workspace, Source::Desktop, w, cx);
        }
        if !self.focus_in_host(notice.owner, w, cx, |app, cx| {
            if !app.workspace.undo_close(&notice.offer) {
                return false;
            }
            app.prepare_action(ActionPolicy::Workspace, Source::Desktop, w, cx);
            cx.notify();
            true
        }) {
            self.feedback
                .show("This close can no longer be undone.", cx);
        }
    }

    fn prepare_action(
        &mut self,
        policy: ActionPolicy,
        source: Source,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(source, Source::Host) {
            self.previews.preview = None;
        }
        if policy == ActionPolicy::ClosePaneList {
            self.sidebar.close_pane_list();
        }
        if policy != ActionPolicy::KeepPendingPaste {
            self.input.keyboard.pending_paste = None;
        }
        if policy != ActionPolicy::WindowOnly {
            self.panel.focused = false;
            if self.overlay.close_review.is_none() {
                self.overlay.tab_overview = None;
            }
            self.workspace.remember_focus(&self.machines, w, cx);
        }

        self.input.shortcuts.clear();

        if policy != ActionPolicy::KeepPalette {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        }
    }
}
