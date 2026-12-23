use super::super::edit::Draft;
use super::widgets::{button, group, row};
use super::{Field, SettingsView};
use crate::components::font::FontSize;
use crate::query::Query;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Context, Div, Window, div, px};
use kade_config::Terminal;
use kade_config::theme::{MAX_FONT_SIZE, MIN_FONT_SIZE};

impl SettingsView {
    pub(super) fn sync_family(&mut self) {
        self.fields[Field::Family.index()] =
            Query::from(self.appearance().1.font_family.unwrap_or_default());
    }

    pub(super) fn adjust_font(&mut self, current: u8, delta: i8, cx: &mut Context<Self>) {
        let size = current
            .saturating_add_signed(delta)
            .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.change(|edits| edits.font_size = Some(size), cx);
    }

    pub(super) fn font_form(
        &self,
        ui: Ui,
        draft: &Draft,
        terminal: &Terminal,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let size = terminal
            .font_size
            .map_or(FontSize::DEFAULT, FontSize::from_points)
            .points();
        let ligatures = terminal.ligatures.unwrap_or(true);
        let font_reset = draft.edits.font_family.is_some()
            || draft.edits.font_size.is_some()
            || draft.edits.ligatures.is_some();
        group(ui, "Terminal font")
            .child(row(ui, "Font family").child(self.field(Field::Family, ui, w, cx).w(px(188.))))
            .child(
                row(ui, "Font size").child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            button(ui, "settings-font-smaller", "−", false)
                                .aria_label("Decrease font size")
                                .when(size > MIN_FONT_SIZE, |button| {
                                    button.on_click(cx.listener(move |view, _, _, cx| {
                                        view.adjust_font(size, -1, cx);
                                    }))
                                })
                                .when(size <= MIN_FONT_SIZE, |button| {
                                    button.opacity(0.45).tab_stop(false)
                                }),
                        )
                        .child(div().w(px(45.)).text_center().child(format!("{size} pt")))
                        .child(
                            button(ui, "settings-font-larger", "+", false)
                                .aria_label("Increase font size")
                                .when(size < MAX_FONT_SIZE, |button| {
                                    button.on_click(cx.listener(move |view, _, _, cx| {
                                        view.adjust_font(size, 1, cx);
                                    }))
                                })
                                .when(size >= MAX_FONT_SIZE, |button| {
                                    button.opacity(0.45).tab_stop(false)
                                }),
                        ),
                ),
            )
            .child(
                row(ui, "Ligatures").child(
                    button(
                        ui,
                        "settings-ligatures",
                        if ligatures { "On" } else { "Off" },
                        ligatures,
                    )
                    .aria_label("Toggle ligatures")
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.change(|edits| edits.ligatures = Some(!ligatures), cx);
                    })),
                ),
            )
            .when(font_reset, |font| {
                font.child(div().flex().justify_end().child(
                    button(ui, "settings-reset-font", "Reset font", false).on_click(cx.listener(
                        |view, _, _, cx| {
                            view.change(
                                |edits| {
                                    edits.font_family = None;
                                    edits.font_size = None;
                                    edits.ligatures = None;
                                },
                                cx,
                            );
                            view.sync_family();
                        },
                    )),
                ))
            })
    }
}
