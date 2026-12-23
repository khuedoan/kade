use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Div, ElementId, FontWeight, Role, SharedString, Stateful, div, px, rgb};

pub(super) fn button(
    ui: Ui,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_stop(true)
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(28.))
        .h(px(30.))
        .px_2()
        .text_color(rgb(ui.title))
        .border_1()
        .border_color(rgb(ui.edge))
        .rounded_md()
        .cursor_pointer()
        .truncate()
        .bg(rgb(if active { ui.selection } else { ui.surface }))
        .hover(|style| style.bg(rgb(ui.selection)))
        .focus_visible(|style| style.border_color(rgb(ui.focus)))
        .child(label)
}

pub(super) fn section_title(ui: Ui, title: &'static str) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ui.title))
        .child(title)
}

pub(super) fn group(ui: Ui, title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .rounded_md()
        .bg(rgb(ui.surface))
        .border_1()
        .border_color(rgb(ui.edge))
        .p_3()
        .child(section_title(ui, title).pb_2())
}

pub(super) fn row(ui: Ui, label: &str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .min_h(px(30.))
        .gap_2()
        .pb_1()
        .border_b_1()
        .border_color(rgb(ui.edge))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(ui.text))
                .child(label.to_owned()),
        )
}
