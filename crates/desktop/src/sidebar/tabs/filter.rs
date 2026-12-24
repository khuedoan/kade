use crate::components::buttons::Tool;
use crate::components::chrome::{Pressable as _, metrics};
use crate::components::{buttons, query_field};
use crate::sidebar::menu;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Role, div, px, rgb, rgba};

#[derive(Clone, Copy)]
pub(super) enum Search {
    Tabs,
    Activity,
}

impl Search {
    const fn tool(self) -> Tool {
        match self {
            Self::Tabs => Tool::Filter,
            Self::Activity => Tool::FindActivity,
        }
    }

    fn filtered(self, app: &Desktop, cx: &Context<Desktop>) -> bool {
        app.machines
            .sidebar_options(cx)
            .is_some_and(|options| match self {
                Self::Tabs => options.filters_hosts(),
                Self::Activity => options.filters_activity(),
            })
    }

    const fn placeholder(self) -> &'static str {
        match self {
            Self::Tabs => "Filter",
            Self::Activity => "Find activity",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Width {
    Full,
    Compact,
}

impl Width {
    pub(super) const fn for_footer(width: f32) -> Self {
        const ACTIONS: f32 = 2. * metrics::SIDEBAR_PITCH;
        const MIN_INPUT: f32 = 3. * metrics::LABEL;

        let field = width - metrics::TEXT_INSET - metrics::BUTTON_INSET - ACTIONS;
        let input = field - metrics::TAB_LABEL_START - metrics::BUTTON;
        if input >= MIN_INPUT {
            Self::Full
        } else {
            Self::Compact
        }
    }
}

fn surface(ui: Ui) -> Div {
    div()
        .flex()
        .items_center()
        .text_size(px(metrics::LABEL))
        .text_color(rgb(ui.muted))
        .flex_1()
        .min_w_0()
        .h(px(metrics::ROW_HEIGHT))
        .rounded_full()
        .bg(rgba((ui.text << 8) | 0x0d))
}

fn menu(search: Search, ui: Ui, app: &Desktop, cx: &Context<Desktop>) -> impl IntoElement {
    let active = search.filtered(app, cx);
    let color = if active { ui.title } else { ui.muted };
    div()
        .id("host-filter")
        .debug_selector(|| "host-filter".to_owned())
        .role(Role::Button)
        .aria_label("Machines and filters")
        .aria_selected(active)
        .tooltip(buttons::tooltip("Machines and filters".into(), ui))
        .cursor_pointer()
        .flex_none()
        .size(px(metrics::BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .when(active, |row| row.bg(rgb(ui.selection)))
        .hover(|row| row.bg(rgb(ui.surface)))
        .child(
            div()
                .size(px(metrics::ICON))
                .rounded_full()
                .border_1()
                .border_color(rgb(color))
                .flex()
                .items_center()
                .justify_center()
                .child(buttons::icon("list-filter", metrics::ICON - 5., color)),
        )
        .on_press(cx.listener(|app, _, window, cx| menu::open(app, window, cx)))
}

pub(super) fn control(
    app: &Desktop,
    search: Search,
    width: Width,
    ui: Ui,
    cx: &Context<Desktop>,
) -> Div {
    let details = app.tool_details(search.tool(), cx);
    let placeholder = search.placeholder();
    let (query, editor) = match search {
        Search::Tabs => (
            app.machines.sidebar_filter(cx),
            app.overlay.sidebar_filter_palette(),
        ),
        Search::Activity => ("", None),
    };

    let row = div()
        .flex()
        .items_center()
        .flex_1()
        .min_w_0()
        .h_full()
        .when(width == Width::Full, |row| row.pl(px(metrics::STEP)))
        .pr(px(metrics::STEP));
    let action = details.action;
    let field = surface(ui).child(menu(search, ui, app, cx));
    let field = if let Some(palette) = editor {
        field.child(row.child(query_field::editor(
            "sidebar-filter-query",
            details.label,
            placeholder,
            ui,
            palette,
            cx,
        )))
    } else {
        let text = if query.is_empty() { placeholder } else { query };

        field.child(
            row.id("filter-sidebar")
                .debug_selector(|| "filter-sidebar".into())
                .role(Role::Button)
                .aria_label(details.label)
                .map(
                    app.input
                        .tool_hint(ui, details.label, action, cx.platform_info().os),
                )
                .cursor_pointer()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(!query.is_empty(), |label| label.text_color(rgb(ui.text)))
                        .child(text.to_owned()),
                )
                .on_press(cx.listener(move |app, _, w, cx| app.run(&action.into(), w, cx))),
        )
    };

    field.when(!query.is_empty(), |row| {
        row.child(
            buttons::toolbar_button(ui, "clear-filter", "x", "Clear sidebar filter")
                .mr(px(metrics::STEP))
                .size(px(metrics::TAB_ICON))
                .flex_shrink_0()
                .on_press(cx.listener(|app, _, _, cx| {
                    app.machines.set_sidebar_filter("", cx);

                    if app.overlay.sidebar_filter_palette().is_some() {
                        app.overlay
                            .dismiss_palette(&mut app.workspace, &mut app.input);
                    }

                    cx.notify();
                })),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::Width;
    use crate::components::WORKSPACE_SIDEBAR_WIDTH;
    use crate::components::chrome::metrics;
    use crate::layout;
    use kade_config::Workspace;

    #[test]
    fn the_smallest_sidebar_still_fits_a_query_and_its_clear_button() {
        let width = layout::logical_pixels(Workspace::MIN_SIDEBAR_WIDTH);
        let available = width
            - metrics::TEXT_INSET
            - metrics::BUTTON_INSET
            - metrics::SIDEBAR_PITCH
            - metrics::SIDEBAR_PITCH
            - metrics::FIELD_INSET
            - metrics::BUTTON;

        assert!(available >= 2. * metrics::LABEL);
        assert!(Width::for_footer(width) == Width::Compact);
        assert!(Width::for_footer(layout::logical_pixels(WORKSPACE_SIDEBAR_WIDTH)) == Width::Full);
    }
}
