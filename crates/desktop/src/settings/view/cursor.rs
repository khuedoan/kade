use super::super::edit::{CursorEdit, Edits};
use super::SettingsView;
use super::widgets::{button, group};
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Context, Div, div, rgb};
use kade_config::Terminal;
use kade_config::theme::{CursorEffect, CursorEffectMotion};

const EFFECTS: [(CursorEffect, &str); 8] = [
    (CursorEffect::Off, "Off"),
    (CursorEffect::Trail, "Trail"),
    (CursorEffect::Sweep, "Sweep"),
    (CursorEffect::Comet, "Comet"),
    (CursorEffect::Glow, "Glow"),
    (CursorEffect::Blaze, "Blaze"),
    (CursorEffect::Gradient, "Gradient"),
    (CursorEffect::Rainbow, "Rainbow"),
];

const MOTION: [(CursorEffectMotion, &str); 2] = [
    (CursorEffectMotion::Animated, "Animated"),
    (CursorEffectMotion::Static, "Static"),
];

pub(super) fn form(ui: Ui, terminal: &Terminal, edits: &Edits, cx: &Context<SettingsView>) -> Div {
    group(ui, "Cursor")
        .child(options(
            ui,
            "Effect",
            EFFECTS,
            terminal.cursor_effect,
            CursorEdit::Effect,
            cx,
        ))
        .child(options(
            ui,
            "Motion",
            MOTION,
            terminal.cursor_effect_motion,
            CursorEdit::Motion,
            cx,
        ))
        .when(edits.has_cursor_override(), |form| {
            form.child(
                div().flex().justify_end().child(
                    button(ui, "settings-reset-cursor", "Reset cursor", false)
                        .debug_selector(|| "settings-reset-cursor".to_owned())
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.change(|edits| edits.set_cursor(CursorEdit::Reset), cx);
                        })),
                ),
            )
        })
}

fn options<T: Copy + Eq + 'static>(
    ui: Ui,
    label: &'static str,
    options: impl IntoIterator<Item = (T, &'static str)>,
    current: T,
    edit: fn(T) -> CursorEdit,
    cx: &Context<SettingsView>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .pb_2()
        .child(div().text_color(rgb(ui.text)).child(label))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(options.into_iter().map(|(value, caption)| {
                    let id = format!(
                        "settings-cursor-{}-{}",
                        label.to_ascii_lowercase(),
                        caption.to_ascii_lowercase()
                    );
                    button(ui, id.clone(), caption, value == current)
                        .debug_selector(move || id)
                        .aria_label(format!("{label}, {caption}"))
                        .aria_selected(value == current)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.change(|edits| edits.set_cursor(edit(value)), cx);
                        }))
                })),
        )
}
