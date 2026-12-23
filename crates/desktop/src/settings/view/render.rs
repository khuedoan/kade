use super::shortcuts::RecordBy;
use super::theme::Flow;
use super::widgets::{button, group, section_title};
use super::{Field, Notice, Section, SettingsView, matches};
use crate::components::chrome::metrics;
#[cfg(target_os = "macos")]
use crate::platform::macos::SHORTCUT_CONTEXT;
use crate::theme::Ui;
use crate::window::titlebar;
use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, FontWeight, Role, Stateful, Window, div, px, rgb};
use kade_config::Terminal;
use kade_config::theme::{Appearance, Theme};

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (theme, terminal) = self.preview_appearance();
        let ui = theme.resolve(super::system_light(window)).ui;
        let narrow = window.viewport_size().width < px(695.);
        let query = self.query(Field::Search).as_str().trim().to_lowercase();
        let content = self.content(ui, &theme, &terminal, &query, window, cx);
        let show_preview = self.draft.is_some()
            && (self.theme_flow.active()
                || matches!(
                    self.section,
                    Section::Appearance | Section::Font | Section::Cursor
                )
                || !query.is_empty());
        if !show_preview {
            self.preview.stop();
        }
        let preview = show_preview.then(|| {
            let scheme = if self.theme_flow.active()
                || self.section == Section::Appearance
                || !query.is_empty()
            {
                theme.scheme(self.appearance)
            } else {
                theme.resolve(super::system_light(window))
            };
            let preview = self.preview.render(scheme, &terminal, window, cx);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .when(!narrow, |column| column.w(px(288.)).flex_shrink_0())
                .child(section_title(ui, "Terminal preview"))
                .child(preview)
        });
        let (inline_preview, side_preview) = if narrow {
            (preview, None)
        } else {
            (None, preview)
        };

        let root = div().id("settings");
        #[cfg(target_os = "macos")]
        let root = root.when(self.recording.is_some(), |root| {
            root.key_context(SHORTCUT_CONTEXT)
        });

        root.debug_selector(|| "settings".to_owned())
            .track_focus(&self.recorder_focus)
            .capture_key_down(cx.listener(Self::key_down))
            .on_key_down(cx.listener(Self::command_key))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(ui.chrome))
            .text_color(rgb(ui.text))
            .text_size(px(metrics::LABEL))
            .children(titlebar::panel(
                window,
                ui,
                "Settings",
                cx.listener(|view, _, window, cx| {
                    if view.can_close(cx) {
                        window.remove_window();
                    }
                }),
            ))
            .child(self.header(narrow, ui, window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_5()
                    .p_4()
                    .child(
                        div()
                            .id("settings-scroll")
                            .debug_selector(|| "settings-form".to_owned())
                            .when(!self.theme_flow.active(), |form| {
                                form.track_scroll(&self.scroll)
                            })
                            .overflow_y_scroll()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .children(inline_preview)
                            .child(content)
                            .when(self.draft.is_none(), |body| {
                                body.child("Fix the configuration file, then select Reload saved.")
                            }),
                    )
                    .children(side_preview),
            )
            .child(self.footer(ui, cx))
    }
}

impl SettingsView {
    fn header(&self, narrow: bool, ui: Ui, window: &Window, cx: &Context<Self>) -> Div {
        let client = titlebar::show_controls(window);
        div()
            .flex()
            .when(!client || narrow, Styled::flex_col)
            .when(client && !narrow, |row| {
                row.flex_row_reverse().items_center().justify_between()
            })
            .gap_3()
            .px_4()
            .pt_4()
            .pb_3()
            .border_b_1()
            .border_color(rgb(ui.edge))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .justify_between()
                    .when(narrow, Styled::flex_col)
                    .when(!narrow, Styled::items_center)
                    .when(!client, |row| {
                        row.child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(ui.title))
                                .child("Settings"),
                        )
                    })
                    .when(!self.theme_flow.active(), |header| {
                        header.child(
                            self.field(Field::Search, ui, window, cx)
                                .when(!narrow, |field| field.w(px(244.))),
                        )
                    }),
            )
            .when(!self.theme_flow.active(), |header| {
                let searching = !self.query(Field::Search).as_str().trim().is_empty();
                header.child(div().flex().gap_1().children(Section::ALL.into_iter().map(
                    |section| {
                        button(
                            ui,
                            section.label(),
                            section.label(),
                            !searching && section == self.section,
                        )
                        .aria_selected(!searching && section == self.section)
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.select_section(section, cx)),
                        )
                    },
                )))
            })
    }

    fn content(
        &self,
        ui: Ui,
        theme: &Theme,
        terminal: &Terminal,
        query: &str,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        match &self.theme_flow {
            Flow::Idle => {}
            Flow::Choosing => return group(ui, "Import theme").child("Choose a theme file."),
            Flow::Preview { theme, .. } => {
                return group(ui, "Preview theme")
                    .child(
                        div()
                            .whitespace_normal()
                            .child(theme.name.as_str().to_owned()),
                    )
                    .child(
                        div()
                            .text_color(rgb(ui.muted))
                            .child(match self.appearance {
                                Appearance::Light => "Light terminal palette",
                                Appearance::Dark => "Dark terminal palette",
                            }),
                    );
            }
        }

        let mut panels = Vec::<AnyElement>::new();
        let includes = |section| !query.is_empty() || self.section == section;
        if includes(Section::General) {
            panels.extend(
                self.general_forms(ui, query, cx)
                    .map(IntoElement::into_any_element),
            );
        }
        if includes(Section::Cursor)
            && let Some(draft) = &self.draft
            && matches(
                query,
                &[
                    "terminal cursor effect motion animation animated static trail sweep comet glow blaze gradient rainbow",
                ],
            )
        {
            panels.push(super::cursor::form(ui, terminal, &draft.edits, cx).into_any_element());
        }
        if includes(Section::Appearance)
            && let Some(draft) = &self.draft
            && matches(
                query,
                &[
                    "Appearance",
                    "theme",
                    "light",
                    "dark",
                    "system",
                    "terminal color palette",
                    "ANSI",
                    "cursor color",
                    "background",
                    "foreground",
                    "selection",
                    "import saved themes Ghostty iTerm2",
                ],
            )
        {
            panels.push(
                self.appearance_form(ui, draft, theme, window, cx)
                    .into_any_element(),
            );
        }
        if includes(Section::Font)
            && let Some(draft) = &self.draft
            && matches(query, &["Font Terminal family size typography ligatures"])
        {
            panels.push(
                self.font_form(ui, draft, terminal, window, cx)
                    .into_any_element(),
            );
        }
        if includes(Section::Shortcuts)
            && let Some(draft) = &self.draft
            && let Some(form) = self.shortcuts_form(ui, draft, query, cx)
        {
            panels.push(form.into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .pb_1()
            .when(!query.is_empty() && panels.is_empty(), |body| {
                body.text_color(rgb(ui.muted))
                    .child("No settings match your search.")
            })
            .children(panels)
    }

    fn footer(&self, ui: Ui, cx: &Context<Self>) -> Div {
        match &self.theme_flow {
            Flow::Idle => {}
            Flow::Choosing => return footer_bar(ui),
            Flow::Preview { error, .. } => {
                return footer_bar(ui)
                    .when_some(error.as_ref(), |bar, error| {
                        bar.child(status_text(error, ui.error))
                    })
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_1()
                            .child(
                                button(ui, "settings-cancel-theme", "Cancel", false)
                                    .debug_selector(|| "settings-cancel-theme".to_owned())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.cancel_theme(window, cx);
                                    })),
                            )
                            .child(
                                button(ui, "settings-save", "Save", true)
                                    .debug_selector(|| "settings-save".to_owned())
                                    .on_click(cx.listener(|view, _, _, cx| view.save(cx))),
                            ),
                    );
            }
        }
        let status = match self.notice.as_ref() {
            Some(Notice::Error(text)) => Some((text.as_str(), ui.error)),
            Some(Notice::Status(text)) => Some((*text, ui.muted)),
            None if self.recording.is_some() => {
                let prompt = match self.record_by {
                    RecordBy::KeyName => "Press a key combination. Press Esc to cancel.",
                    RecordBy::Position => {
                        "Press the shortcut keys to record the position. Esc cancels."
                    }
                };
                Some((prompt, ui.muted))
            }
            None if self.dirty() => Some(("Unsaved changes", ui.muted)),
            None => None,
        };
        let dirty = self.dirty();
        let can_save = dirty && self.validate_fields().is_ok();
        let reload_label = if dirty {
            "Discard draft"
        } else {
            "Reload saved"
        };
        footer_bar(ui)
            .when_some(status, |bar, (text, color)| {
                bar.child(status_text(text, color))
            })
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        button(ui, "settings-open-config", "Open config.lua", false)
                            .on_click(cx.listener(|view, _, _, cx| view.open_config(cx))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                button(ui, "settings-reload", reload_label, false)
                                    .debug_selector(|| "settings-reload".to_owned())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.recording = None;
                                        view.notice = None;
                                        view.load(window);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button(ui, "settings-save", "Save", can_save)
                                    .debug_selector(|| "settings-save".to_owned())
                                    .when(!can_save, |button| button.opacity(0.45).tab_stop(false))
                                    .when(can_save, |button| {
                                        button.on_click(cx.listener(|view, _, _, cx| view.save(cx)))
                                    }),
                            ),
                    ),
            )
    }
}

fn footer_bar(ui: Ui) -> Div {
    div()
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(rgb(ui.edge))
        .gap_2()
        .px_4()
        .py_3()
}

fn status_text(text: &str, color: u32) -> Stateful<Div> {
    div()
        .id("settings-status")
        .debug_selector(|| "settings-status".to_owned())
        .role(Role::Status)
        .aria_label(text.to_owned())
        .text_color(rgb(color))
        .whitespace_normal()
        .line_clamp(3)
        .child(text.to_owned())
}
