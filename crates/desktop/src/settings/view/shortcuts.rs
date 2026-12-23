use super::super::edit::Draft;
use super::widgets::{button, group, row};
use super::{Field, Notice, SettingsView, matches};
use crate::components::buttons;
use crate::platform::keyboard::{key_modifiers, physical_key};
#[cfg(target_os = "macos")]
use crate::platform::macos::window_shortcut_owner;
use crate::theme::Ui;
use anyhow::{Context as _, Result, ensure};
use gpui::prelude::*;
use gpui::{Context, Div, KeyDownEvent, Keystroke, SharedString, Window, div, px};
use kade_config::commands::Builtin;
use kade_config::key::{self, Modifiers};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordBy {
    KeyName,
    Position,
}

impl SettingsView {
    pub(super) fn shortcut_key(
        &mut self,
        action: Builtin,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let k = &event.keystroke;
        if event.is_held || modifier_key(&k.key) {
            return;
        }
        if k.key == "escape" && k.modifiers == gpui::Modifiers::default() {
            self.recording = None;
            self.notice = None;
            self.field_focus[Field::Search.index()].focus(window, cx);
        } else if let Some(draft) = &mut self.draft {
            match recorded_chord(event, self.record_by)
                .and_then(|key| draft.assign(action, Some(key)))
            {
                Ok(()) => {
                    self.recording = None;
                    self.notice = None;
                    self.field_focus[Field::Search.index()].focus(window, cx);
                }
                Err(error) => self.notice = Some(Notice::Error(error.to_string())),
            }
        }
        cx.notify();
    }

    pub(super) fn shortcuts_form(
        &self,
        ui: Ui,
        draft: &Draft,
        query: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let mut actions: Vec<_> = Builtin::ALL
            .iter()
            .copied()
            .filter(|&action| {
                let labels = [
                    action.label(),
                    action.invocation(),
                    draft.shortcuts.hint(action.invocation()),
                    "shortcuts keyboard",
                ];
                query
                    .split_whitespace()
                    .all(|word| matches(word, &labels) || matches(word, action.keywords()))
            })
            .collect();
        if actions.is_empty() {
            return None;
        }
        actions.sort_by_key(|action| action.label().to_ascii_lowercase());

        let form = group(ui, "Keyboard shortcuts").child(self.recording_method(ui, cx));
        Some(form.children(actions.into_iter().map(|action| {
            let id = action.invocation();
            let shortcut = draft.shortcuts.hint(id);
            let recording = self.recording == Some(action);
            let label: SharedString = if recording {
                "Press a shortcut…".into()
            } else if shortcut.is_empty() {
                "Record".into()
            } else {
                buttons::shortcut_label(shortcut, cx.platform_info().os).into()
            };
            let record = format!("settings-record-{id}");
            row(ui, action.label()).child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(
                        button(ui, record, label.clone(), recording)
                            .debug_selector(move || format!("settings-record-{id}"))
                            .aria_label(format!("Record shortcut for {}", action.label()))
                            .aria_description(label)
                            .max_w(px(200.))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.notice = None;
                                view.recording = (view.recording != Some(action)).then_some(action);
                                if view.recording.is_some() {
                                    view.recorder_focus.focus(window, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .when(draft.edits.shortcuts.contains_key(id), |keys| {
                        keys.child(
                            button(ui, format!("settings-reset-{id}"), "Reset", false)
                                .debug_selector(move || format!("settings-reset-{id}"))
                                .aria_label(format!("Reset shortcut for {}", action.label()))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if let Some(draft) = &mut view.draft {
                                        view.recording = None;
                                        view.notice = draft
                                            .assign(action, None)
                                            .err()
                                            .map(|error| Notice::Error(error.to_string()));
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
        })))
    }

    fn recording_method(&self, ui: Ui, cx: &Context<Self>) -> Div {
        let methods = [
            (RecordBy::KeyName, "Key name", "settings-record-name"),
            (RecordBy::Position, "Position", "settings-record-position"),
        ];
        row(ui, "Record by").child(div().flex().gap_1().children(methods.into_iter().map(
            |(method, label, id)| {
                let selected = self.record_by == method;
                button(ui, id, label, selected)
                    .debug_selector(move || id.to_owned())
                    .aria_label(format!("Record by {}", label.to_ascii_lowercase()))
                    .aria_selected(selected)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.record_by = method;
                        view.notice = None;
                        if view.recording.is_some() {
                            view.recorder_focus.focus(window, cx);
                        }
                        cx.notify();
                    }))
            },
        )))
    }
}

fn modifier_key(key: &str) -> bool {
    matches!(
        key,
        "shift" | "alt" | "control" | "super" | "platform" | "command" | "ctrl" | "fn"
    )
}

fn recorded_chord(event: &KeyDownEvent, method: RecordBy) -> Result<String> {
    let key = &event.keystroke;
    let position = match method {
        RecordBy::KeyName => None,
        RecordBy::Position => Some(
            physical_key(event)
                .context("No position for this key. Try another key or select Key name.")?,
        ),
    };
    let mods = position.map_or_else(|| key_modifiers(key.modifiers), key::PhysicalKey::modifiers);
    ensure!(
        key::function_index(&key.key).is_some()
            || !key.modifiers.function
                && mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::PLATFORM),
        "Use Ctrl, Alt, or Super with a key. You can also use a function key."
    );

    if let Some(position) = position {
        #[cfg(target_os = "macos")]
        if let Some(owner) = window_shortcut_owner(&logical_chord(key)) {
            anyhow::bail!("This shortcut is already assigned to {owner}");
        }
        return Ok(chord(mods, &format!("physical:{}", position.code())));
    }
    Ok(logical_chord(key))
}

fn logical_chord(key: &Keystroke) -> String {
    let mut mods = key_modifiers(key.modifiers);
    let base = match key.key.as_str() {
        "+" => {
            mods.insert(Modifiers::SHIFT);
            "="
        }
        ">" => {
            mods.insert(Modifiers::SHIFT);
            "."
        }
        other => other,
    };

    chord(mods, base)
}

fn chord(mods: Modifiers, base: &str) -> String {
    let mut label = String::new();
    for (flag, name) in [
        (Modifiers::CONTROL, "ctrl+"),
        (Modifiers::ALT, "alt+"),
        (Modifiers::SHIFT, "shift+"),
        (
            Modifiers::PLATFORM,
            if cfg!(target_os = "macos") {
                "cmd+"
            } else {
                "super+"
            },
        ),
    ] {
        if mods.contains(flag) {
            label.push_str(name);
        }
    }
    label.push_str(base);
    label
}
