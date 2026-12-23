use crate::actions::Command;
use crate::components::{buttons, chrome};
use crate::layout;
use crate::platform::keyboard::{key_modifiers, physical_key};
use crate::settings::Settings;
use crate::theme::readable_accent;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
#[cfg(test)]
use anyhow::Result;
use gpui::prelude::*;
use gpui::{Context, Div, KeyDownEvent, Keystroke, div, px, rgb};
#[cfg(test)]
use kade_config::commands::Builtin;
use kade_config::commands::{Invocation, binding_label};
use kade_config::shortcuts::{self, Engine, SEQUENCE_TIMEOUT};
#[cfg(test)]
use kade_protocol::api::window::SplitDirection;

pub(crate) type Shortcuts = Engine<Command>;
pub(crate) type KeyMatch = shortcuts::KeyMatch<Command>;

pub(crate) fn default_command(key: &Keystroke) -> Option<Command> {
    if key.modifiers.function {
        return None;
    }
    Invocation::shortcut(&key.key, key_modifiers(key.modifiers)).map(Command::from)
}

impl Desktop {
    pub(crate) fn match_shortcut(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> KeyMatch {
        let key = &event.keystroke;
        let before = self.input.shortcuts.deadline();
        let mode = self.input.shortcuts.mode();
        let m = key.modifiers;
        let entering_text = self
            .overlay
            .palette
            .as_ref()
            .is_some_and(|palette| !palette.pane_menu() || !(m.alt || m.control || m.platform));

        let result = self.input.shortcuts.key_with_physical(
            &key.key,
            key_modifiers(m),
            physical_key(event),
            entering_text,
        );

        if mode != self.input.shortcuts.mode() {
            cx.notify();
        }

        if before != self.input.shortcuts.deadline() {
            cx.notify();
            if let Some(deadline) = self.input.shortcuts.deadline() {
                let timer = cx.background_executor().timer(SEQUENCE_TIMEOUT);
                Self::on_ready(cx, timer, move |app, (), cx| {
                    if app.input.shortcuts.deadline() == Some(deadline) {
                        app.input.shortcuts.clear();
                        cx.notify();
                    }
                })
                .detach();
            }
        }

        result
    }
}

impl InputState {
    pub(crate) fn shortcut_notice(
        &self,
        settings: &Settings,
        overlay: &Overlay,
        width: i32,
        height: i32,
        os: gpui::OperatingSystem,
    ) -> Option<Div> {
        let title = if let Some(pending) = &self.keyboard.pending_paste {
            if pending.transfer.is_some() {
                return None;
            }

            "Pasting · Esc cancels".to_owned()
        } else if self.shortcuts.waiting() {
            "Waiting for next shortcut key · Esc cancels".to_owned()
        } else {
            let name = self
                .shortcuts
                .mode_name()
                .filter(|_| overlay.palette.is_none())?;
            format!("{name} mode · Esc exits")
        };

        let ui = settings.ui();
        let mut notice = chrome::dialog(ui, ui.surface)
            .absolute()
            .bottom_3()
            .left_3()
            .max_w(px(layout::logical_pixels((width - 24).clamp(1, 460))))
            .px_3()
            .py_2()
            .text_sm()
            .child(div().truncate().child(title));

        if self.keyboard.pending_paste.is_none() {
            let mut hints = self.shortcuts.next_keys(overlay.palette.is_some());
            let rows = usize::try_from((height - 64) / 24)
                .unwrap_or_default()
                .min(8);

            for (keys, action) in hints.by_ref().take(rows) {
                notice = notice.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .text_color(rgb(readable_accent(ui.accent, ui.surface)))
                                .truncate()
                                .child(buttons::shortcut_label(keys, os)),
                        )
                        .child(div().truncate().child(binding_label(action).into_owned())),
                );
            }

            if rows > 0 && hints.next().is_some() {
                notice = notice.child(div().text_color(rgb(ui.muted)).child("…"));
            }
        }

        Some(notice)
    }
}
