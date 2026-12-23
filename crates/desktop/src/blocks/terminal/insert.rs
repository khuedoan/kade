use crate::blocks::preview::{ActiveTransfer, Upload};
use crate::components::feedback::Feedback;
use crate::components::{buttons, chrome};
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::{InputState, PendingInput};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{Context, Div, Role, Stateful, div, px, rgb};
use kade_client::PaneId;
use kade_client::terminal::ScreenStatus as Status;
use kade_protocol::terminal::ControlState;
use kade_terminal::{Paste, PasteConfirmation};

pub(crate) struct PendingPaste {
    _task: gpui::Task<()>,
    pub pane: PaneId,
    window: gpui::AnyWindowHandle,
    claim: [u8; 16],

    pub input: PendingInput,
    pub transfer: Option<ActiveTransfer>,
}

pub(crate) struct PendingInsert {
    pub pane: PaneId,
    pub claim: [u8; 16],
    pub content: Insertion,
}

pub(crate) enum Insertion {
    Upload(Vec<Upload>),
    Paste(PasteConfirmation),
}

impl Desktop {
    pub(in crate::blocks) fn finish_paste(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<PendingInput> {
        let pending = self.input.keyboard.pending_paste.take()?;
        cx.notify();

        if pending.input.overflowed() {
            return None;
        }

        let pane = pending.pane;
        if cx.active_window() != Some(pending.window)
            || !self.machines.is_visible_host(cx)
            || self.workspace.layout().focused() != Some(pane)
            || !self.workspace.live_input(pane)
            || self.workspace.panes()[&pane].claim_key != pending.claim
            || self.input.keyboard.composition.is_some()
            || pending.transfer.is_none() && !self.accepts_composition(pane)
        {
            self.feedback
                .show("Paste canceled because the target changed", cx);
            return None;
        }

        Some(pending.input)
    }

    pub(crate) fn finish_insert_prompt(&mut self, accepted: bool, cx: &mut Context<Self>) {
        let Some(PendingInsert {
            pane,
            claim,
            content,
        }) = self.input.keyboard.pending_insert.take()
        else {
            return;
        };

        cx.notify();

        if !accepted
            || !self.machines.is_visible_host(cx)
            || !self.accepts_composition(pane)
            || !self.workspace.live_input(pane)
            || self.workspace.panes()[&pane].claim_key != claim
        {
            return;
        }

        match content {
            Insertion::Upload(files) => self.start_upload(files, true, cx),
            Insertion::Paste(prompt) => self.paste_clipboard_text(Paste::Confirmed(prompt), cx),
        }
    }
}

impl InputState {
    pub(crate) fn cancel_pane_insert(&mut self, id: PaneId) {
        self.keyboard.composition.take_if(|state| state.pane == id);
        self.keyboard
            .pending_paste
            .take_if(|pending| pending.pane == id);
        self.keyboard
            .pending_insert
            .take_if(|pending| pending.pane == id);
    }

    pub(in crate::blocks) fn begin_paste(
        &mut self,
        workspace: &WorkspaceView,
        feedback: &mut Feedback,
        task: gpui::Task<()>,
        transfer: Option<ActiveTransfer>,
        cx: &mut Context<Desktop>,
    ) {
        let Some(pane) = workspace.layout().focused() else {
            return feedback.show("Focus a live terminal first", cx);
        };
        let Some(window) = cx.active_window().filter(|_| workspace.live_input(pane)) else {
            return feedback.show("Focus a live terminal first", cx);
        };

        self.keyboard.pending_paste = Some(PendingPaste {
            _task: task,
            window,
            pane,
            claim: workspace.panes()[&pane].claim_key,
            input: PendingInput::default(),
            transfer,
        });
        cx.notify();
    }

    pub(crate) fn insert_prompt(
        &self,
        settings: &Settings,
        workspace: &WorkspaceView,
        cx: &Context<Desktop>,
    ) -> Option<Stateful<Div>> {
        use crate::components::chrome::Pressable as _;

        let pending = self.keyboard.pending_insert.as_ref()?;
        let ui = settings.ui();
        let body = chrome::dialog(ui, ui.surface)
            .id("confirm-insert")
            .role(Role::Dialog)
            .aria_label("Confirm insertion")
            .w_full()
            .max_w(px(520.))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm();

        let (body, confirm) = match &pending.content {
            Insertion::Upload(paths) => {
                let client = workspace.host().remote_client()?;

                (
                    body.child(format!("Upload to {}?", workspace.host_display_name()))
                        .child(
                            div()
                                .text_color(rgb(ui.muted))
                                .child(client.target_id().to_string()),
                        )
                        .children(paths.iter().map(|file| div().child(file.label())))
                        .child(div().text_color(rgb(ui.muted)).child(
                            "Folders include hidden files and keep owner execute permission. Links must stay inside the folder.",
                        )),
                    "Upload",
                )
            }
            Insertion::Paste(_) => (
                body.child(format!(
                    "Paste into {}?",
                    workspace.pane_label(workspace.panes().get(&pending.pane)?)
                ))
                .child(div().text_color(rgb(ui.muted)).child(
                    "This text can run commands immediately. Paste only if you trust the source.",
                )),
                "Paste",
            ),
        };

        let buttons = [("Cancel", "Esc", false), (confirm, "Ctrl+Enter", true)].map(
            |(label, key, accept)| {
                let hint = buttons::shortcut_label(key, cx.platform_info().os);
                div()
                    .id(format!("{label} · {key}"))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if accept { ui.accent } else { ui.canvas }))
                    .when(accept, |button| button.text_color(rgb(ui.canvas)))
                    .child(format!("{label} · {hint}"))
                    .on_press(
                        cx.listener(move |app, _, _, cx| app.finish_insert_prompt(accept, cx)),
                    )
            },
        );

        Some(body.child(div().mt_2().flex().justify_end().gap_2().children(buttons)))
    }
}

impl WorkspaceView {
    pub(crate) fn live_input(&self, id: PaneId) -> bool {
        self.panes().get(&id).is_some_and(|pane| {
            matches!(pane.status, Status::Live)
                && !pane.input_paused
                && matches!(pane.control, None | Some(ControlState::Controlling))
        })
    }
}
