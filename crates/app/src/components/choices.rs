use super::buttons;
use crate::actions::{Command, Palette, PromptState};
use crate::components::chrome::Pressable as _;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Stateful, UniformList, UniformListScrollHandle, div, px, rgb, svg};
use kade_protocol::api::client::prompt::{Choice, Pick};
use std::sync::Arc;

fn choice_list(
    cx: &Context<Desktop>,
    id: &'static str,
    count: usize,
    scroll: &UniformListScrollHandle,
    item: impl Fn(usize) -> (Stateful<Div>, Command) + 'static,
) -> UniformList {
    let view = cx.entity();
    gpui::uniform_list(id, count, move |range, window, _| {
        range
            .map(|index| {
                let (row, command) = item(index);
                row.on_press(
                    window.listener_for(&view, move |app, _, w, cx| app.run(&command, w, cx)),
                )
            })
            .collect()
    })
    .w_full()
    .track_scroll(scroll)
}

impl Desktop {
    pub(crate) fn file_link_list(
        ui: Ui,
        files: Vec<Arc<str>>,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> UniformList {
        let selected = palette.selected;
        choice_list(
            cx,
            "file-links",
            files.len(),
            &palette.scroll,
            move |index| {
                let path = &files[index];
                let (dir, name) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
                let dir = if dir.is_empty() { "/" } else { dir };

                let row = buttons::picker_row(ui, Arc::clone(path), path, 34., index == selected)
                    .justify_between()
                    .child(div().min_w_0().truncate().text_sm().child(name.to_owned()))
                    .child(buttons::picker_hint(ui, dir.to_owned()));

                (row, Command::PreviewHostFile(Arc::clone(path)))
            },
        )
    }

    pub(crate) fn choice_footer(
        &self,
        pick: &Pick,
        checked: usize,
        submit: Option<usize>,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let submit = if pick.multiple {
            Some(pick.items.len())
        } else {
            submit
        };

        let key = if pick.multiple {
            "Secondary Enter"
        } else {
            "Enter"
        };
        let shortcut = buttons::shortcut_label(key, cx.platform_info().os);

        div()
            .border_t_1()
            .border_color(rgb(ui.edge))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .text_xs()
            .text_color(rgb(ui.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(pick.multiple, |hint| {
                        hint.child(format!("{checked} selected  ·  Enter toggles"))
                    }),
            )
            .child(div().flex_shrink_0().child(shortcut))
            .child(
                div()
                    .id("submit-prompt")
                    .role(gpui::Role::Button)
                    .max_w(px(170.))
                    .truncate()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .when_some(submit, |button, i| {
                        button
                            .cursor_pointer()
                            .text_color(rgb(ui.title))
                            .bg(rgb(ui.selection))
                            .hover(|b| b.text_color(rgb(ui.accent)))
                            .on_press(cx.listener(move |app, _, w, cx| {
                                app.run(&Command::AnswerPrompt(i), w, cx);
                            }))
                    })
                    .child(pick.confirm.clone().unwrap_or_else(|| "Confirm".into())),
            )
    }

    pub(crate) fn prompt_list(
        ui: Ui,
        pick: Arc<Pick>,
        indices: Vec<usize>,
        palette: &Palette,
        state: &PromptState,
        height: f32,
        cx: &Context<Self>,
    ) -> UniformList {
        let selected = palette.selected;
        let checked = state.checked.clone();
        let query = palette.query.as_str().to_owned();
        let has_icons = pick
            .items
            .iter()
            .any(|item| matches!(item, Choice::Item { icon: Some(_), .. }));

        choice_list(
            cx,
            "prompt-choices",
            indices.len(),
            &palette.scroll,
            move |index| {
                let id = indices[index];
                let (title, subtitle, detail, icon) = match pick.items.get(id) {
                    Some(
                        item @ Choice::Item {
                            subtitle,
                            detail,
                            icon,
                            ..
                        },
                    ) => (
                        item.title(),
                        subtitle.as_deref(),
                        detail.as_deref(),
                        icon.as_deref(),
                    ),
                    Some(item) => (item.title(), None, None, None),
                    None => (query.as_str(), None, Some("Use typed text"), None),
                };

                let marked = checked.contains(&id);
                let description = [
                    subtitle,
                    detail,
                    pick.multiple
                        .then_some(if marked { "Selected" } else { "Unselected" }),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");

                let row = buttons::picker_row(ui, ("choice", id), title, height, index == selected)
                    .aria_description(description)
                    .when(pick.multiple, |row| {
                        row.child(
                            div()
                                .size(px(15.))
                                .flex_shrink_0()
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(if marked { ui.accent } else { ui.muted }))
                                .when(marked, |box_| {
                                    box_.bg(rgb(ui.accent))
                                        .child(buttons::icon("check", 13., ui.canvas))
                                }),
                        )
                    })
                    .when(has_icons, |row| {
                        row.child(div().size(px(16.)).flex_shrink_0().when_some(
                            icon,
                            |slot, icon| {
                                slot.child(
                                    svg()
                                        .path(icon.to_owned())
                                        .size_full()
                                        .text_color(rgb(ui.accent)),
                                )
                            },
                        ))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .truncate()
                                    .text_color(rgb(ui.title))
                                    .child(title.to_owned()),
                            )
                            .when_some(subtitle, |column, text| {
                                column.child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(rgb(ui.muted))
                                        .child(text.to_owned()),
                                )
                            }),
                    )
                    .when_some(detail, |row, text| {
                        row.child(buttons::picker_hint(ui, text.to_owned()))
                    });

                (row, Command::AnswerPrompt(id))
            },
        )
    }
}
