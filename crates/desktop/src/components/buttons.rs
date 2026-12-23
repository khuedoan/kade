mod shortcut;
mod tool;

use crate::components::chrome;
use crate::components::chrome::{Pressable as _, metrics};
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{
    AnyView, App, Div, ElementId, OperatingSystem, Role, SharedString, Stateful, Svg, Window, div,
    px, rgb, svg,
};
use kade_config::commands::Builtin;

pub(crate) use self::shortcut::shortcut_label;
pub(crate) use self::tool::Tool;

struct ToolbarTooltip(SharedString, Ui);

pub(crate) fn tooltip(label: SharedString, ui: Ui) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| cx.new(|_| ToolbarTooltip(label.clone(), ui)).into()
}

pub(crate) fn sidebar_group() -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(px(metrics::SIDEBAR_GAP))
}

impl Render for ToolbarTooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tooltip_surface(self.1).child(tooltip_field(window, self.0.clone(), 4))
    }
}

pub(crate) fn tooltip_field(window: &Window, text: impl Into<SharedString>, lines: usize) -> Div {
    let available = window.viewport_size().width - px(2. * metrics::BUTTON);
    div()
        .max_w(available.clamp(px(0.), px(30. * metrics::LABEL)))
        .whitespace_normal()
        .text_ellipsis()
        .line_clamp(lines)
        .child(text.into())
}

pub(crate) fn tooltip_rows(ui: Ui) -> Div {
    tooltip_surface(ui).flex().flex_col().gap(px(metrics::STEP))
}

pub(crate) fn tooltip_surface(ui: Ui) -> Div {
    div()
        .bg(rgb(ui.surface))
        .border_1()
        .border_color(rgb(ui.edge))
        .rounded_md()
        .shadow_sm()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(rgb(ui.title))
}

pub(crate) fn toolbar_button(
    ui: Ui,
    id: &'static str,
    icon: &'static str,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    chrome::toolbar_button(ui, id, icon, label.clone())
        .debug_selector(|| id.to_owned())
        .tooltip(tooltip(label, ui))
}

pub(crate) fn pane_button(
    ui: Ui,
    id: &'static str,
    icon: &'static str,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    chrome::icon_button(ui, id, icon, label.clone())
        .debug_selector(|| id.to_owned())
        .hover(|style| style.opacity(1.))
        .tooltip(tooltip(label, ui))
}

pub(crate) fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(rgb(color))
}

pub(crate) fn picker_row(
    ui: Ui,
    id: impl Into<ElementId>,
    label: &str,
    height: f32,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.to_owned())
        .when(selected, |row| {
            row.bg(rgb(ui.selection)).aria_active_descendant()
        })
        .when(!selected, |row| row.hover(|r| r.bg(rgb(ui.canvas))))
        .rounded(px(11.))
        .w_full()
        .h(px(height))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
}

pub(crate) fn picker_detail(ui: Ui, text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(rgb(ui.muted))
        .child(text.into())
}

pub(crate) fn picker_hint(ui: Ui, text: impl Into<SharedString>) -> Div {
    picker_detail(ui, text).max_w(px(160.))
}

#[cfg(test)]
mod tests {
    #[test]
    fn pane_actions_register_only_one_hover_style() {
        use crate::theme::DARK;

        // GPUI rejects a second hover style when it constructs the button.
        drop(super::pane_button(
            DARK,
            "pane-menu",
            "ellipsis",
            "Pane actions",
        ));
    }
}
