use crate::components::buttons;
use crate::components::chrome::Pressable as _;
use crate::layout;
use crate::panels::Dock;
use crate::settings::Settings;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, FontWeight, Role, div, px, relative, rgb, svg};
use kade_config::panel::Content;

impl Desktop {
    pub(crate) fn render_panel(&mut self, width: i32, cx: &mut Context<Self>) -> Option<Div> {
        if self.sidebar.focus_mode().is_some() {
            return None;
        }

        let name = self.machines.host_state(cx)?.open_panel.clone()?;
        let desired = self.settings.config.panel_width(&name)?;
        let docked = self.panel_width(width, cx);
        let right_inset = if self.settings.sidebar_on_right() {
            self.docked_sidebar_width(width, cx)
        } else {
            0
        };

        if docked == 0 && !self.panel.focused {
            self.panel.toggle_panel(&self.machines, name, cx);
            return None;
        }

        if self.panel.snapshot.as_ref().is_none_or(|s| s.name != name) {
            self.update_panel(name.clone(), cx);
        }
        self.panel.watch_panel(cx);

        let ui = self.settings.ui();
        let close_icon = if docked == 0 { "chevron-down" } else { "x" };
        let close = buttons::toolbar_button(ui, "panel-close", close_icon, "Close panel");

        let list = div()
            .id("panel-rows")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.panel.scroll)
            .px_2()
            .pb_2()
            .children(
                self.panel
                    .visible()
                    .map(|(i, collapsed)| self.panel.panel_row(&self.settings, i, collapsed, cx)),
            );

        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .min_h_0()
                .bg(rgb(ui.chrome))
                .border_l_1()
                .border_color(rgb(ui.edge))
                .occlude()
                .when(docked > 0, |d| d.w(px(layout::logical_pixels(docked))))
                .when(docked == 0, |d| {
                    d.absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(layout::logical_pixels(right_inset)))
                        .w(px(layout::logical_pixels(
                            (width - right_inset).min(desired),
                        )))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl_4()
                        .pr_2()
                        .h(px(44.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(ui.title))
                                .child(name.clone()),
                        )
                        .child(close.on_press(cx.listener(move |app, _, _, cx| {
                            app.panel.toggle_panel(&app.machines, name.clone(), cx);
                            cx.notify();
                        }))),
                )
                .child(list)
                .when(self.panel.focused, |d| {
                    d.child(
                        div()
                            .px_3()
                            .py_2()
                            .text_xs()
                            .text_color(rgb(ui.muted))
                            .child("↑ ↓ Move   Enter Open   Esc Terminal"),
                    )
                }),
        )
    }
}

impl Dock {
    fn panel_row(
        &self,
        settings: &Settings,
        i: usize,
        collapsed: bool,
        cx: &Context<Desktop>,
    ) -> Div {
        let ui = settings.ui();
        let row = &self.rows[i];
        let selected = self.focused && self.selected == Some(i);

        div().pl(px(12.) * row.depth).py(px(1.)).child(
            div()
                .id(("panel-row", i))
                .px_2()
                .py_1()
                .min_h(px(28.))
                .rounded_md()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .when(matches!(row.content, Content::Button(_)), |r| {
                    r.text_color(rgb(ui.accent))
                })
                .when(selected, |r| {
                    r.bg(rgb(ui.selection)).text_color(rgb(ui.title))
                })
                .when_some(row.target.clone(), |r, target| {
                    let label = match &row.content {
                        Content::Cells(cells) => cells.join(" · "),
                        Content::Tree(text) => format!(
                            "{} · {}",
                            text,
                            if collapsed { "Collapsed" } else { "Expanded" }
                        ),
                        Content::Button(text) => text.clone(),
                        _ => unreachable!("Only table cells, tree nodes and buttons accept input"),
                    };

                    r.role(Role::Button)
                        .aria_label(label)
                        .when(selected, StatefulInteractiveElement::aria_active_descendant)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(ui.selection)))
                        .on_press(cx.listener(move |app, _, w, cx| {
                            app.press_panel(target.clone(), w, cx);
                        }))
                })
                .child(row_content(&row.content, ui, collapsed)),
        )
    }
}

fn row_content(content: &Content, ui: Ui, collapsed: bool) -> Div {
    let base = div().w_full().min_w_0();

    match content {
        Content::Heading(text) => base
            .pt_2()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(ui.title))
            .child(text.clone()),
        Content::Button(text) => base.truncate().child(text.clone()),
        Content::Text(text) => base.text_color(rgb(ui.muted)).child(text.clone()),

        Content::Tree(text) => base
            .flex()
            .items_center()
            .gap_1()
            .child(
                svg()
                    .size(px(14.))
                    .flex_shrink_0()
                    .text_color(rgb(ui.muted))
                    .path(if collapsed {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    }),
            )
            .child(div().truncate().child(text.clone())),

        Content::Progress(text, value) => base
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().truncate().child(text.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ui.muted))
                            .child(format!("{value}%")),
                    ),
            )
            .child(
                div()
                    .mt_1()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(rgb(ui.edge))
                    .child(
                        div()
                            .h_full()
                            .w(relative(f32::from(*value) / 100.))
                            .rounded_full()
                            .bg(rgb(ui.accent)),
                    ),
            ),

        Content::Cells(cells) | Content::Columns(cells) => base
            .flex()
            .gap_2()
            .when(matches!(content, Content::Columns(_)), |d| {
                d.text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.muted))
            })
            .children(
                cells
                    .iter()
                    .map(|c| div().flex_1().min_w_0().truncate().child(c.clone())),
            ),
    }
}
