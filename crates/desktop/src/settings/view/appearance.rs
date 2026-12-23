use super::super::edit::{ColorSlot, Draft, Rgb, hex};
use super::widgets::{button, group, row};
use super::{Field, Notice, SettingsView, system_light};
use crate::components::buttons;
use crate::query::Query;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{ClickEvent, Context, Div, Role, Stateful, Window, div, px, rgb};
use kade_config::theme::{Appearance, Theme, ThemeMode};

impl SettingsView {
    pub(super) fn select_color(
        &mut self,
        appearance: Appearance,
        color: ColorSlot,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = Rgb::try_from(self.query(Field::Color).as_str().to_owned()) {
            self.notice = Some(Notice::Error(error.to_string()));
        } else {
            self.appearance = appearance;
            self.color = color;
            self.sync_color();
        }
        cx.notify();
    }

    pub(super) fn set_theme_mode(
        &mut self,
        mode: Option<ThemeMode>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.change(|edits| edits.mode = mode, cx);
        if Rgb::try_from(self.query(Field::Color).as_str().to_owned()).is_ok() {
            self.use_active_scheme(window);
        }
    }

    pub(super) fn use_active_scheme(&mut self, window: &Window) {
        self.appearance = if self
            .appearance()
            .0
            .resolve(system_light(window))
            .terminal
            .light
        {
            Appearance::Light
        } else {
            Appearance::Dark
        };
        self.sync_color();
    }

    pub(super) fn sync_color(&mut self) {
        let scheme = self.appearance().0;
        let color = self.color.get(&scheme.scheme(self.appearance).terminal);
        self.fields[Field::Color.index()] = Query::from(hex(color));
    }

    pub(super) fn appearance_form(
        &self,
        ui: Ui,
        draft: &Draft,
        theme: &Theme,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let colors = &theme.scheme(self.appearance).terminal;
        let current = self.color;
        let scheme = self.appearance;
        let reset = draft.edits.colors(scheme).contains_key(&current);
        group(ui, "Appearance")
            .child(Self::theme_choices(ui, draft, theme, cx))
            .child(
                row(ui, "Edit palette").child(
                    div().flex().gap_1().children(
                        [(Appearance::Light, "Light"), (Appearance::Dark, "Dark")]
                            .into_iter()
                            .map(|(appearance, label)| {
                                button(
                                    ui,
                                    format!("settings-scheme-{label}"),
                                    label,
                                    appearance == scheme,
                                )
                                .debug_selector(move || format!("settings-scheme-{label}"))
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.select_color(appearance, current, cx);
                                    },
                                ))
                            }),
                    ),
                ),
            )
            .child(Self::theme_library(ui, draft, cx))
            .child(div().flex().flex_col().gap_2().pt_2().children(
                ColorSlot::TEXT.into_iter().map(|slot| {
                    let label = slot.label();
                    row(ui, &label).child(swatch(
                        ui,
                        &label,
                        slot.get(colors),
                        slot == current,
                        cx.listener(move |view, _, _, cx| {
                            view.select_color(scheme, slot, cx);
                        }),
                    ))
                }),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .child(div().text_color(rgb(ui.muted)).child("ANSI colors"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children((0..16).map(|index| {
                                let slot = ColorSlot::Ansi(index);
                                swatch(
                                    ui,
                                    &slot.label(),
                                    slot.get(colors),
                                    slot == current,
                                    cx.listener(move |view, _, _, cx| {
                                        view.select_color(scheme, slot, cx);
                                    }),
                                )
                            })),
                    ),
            )
            .child(
                row(ui, &current.label()).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(self.field(Field::Color, ui, w, cx).w(px(105.)))
                        .when(
                            reset
                                || Rgb::try_from(self.query(Field::Color).as_str().to_owned())
                                    .is_err(),
                            |controls| {
                                controls.child(
                                    button(ui, "settings-reset-color", "Reset", false).on_click(
                                        cx.listener(move |view, _, _, cx| {
                                            view.change(
                                                |edits| {
                                                    edits.colors_mut(scheme).remove(&current);
                                                },
                                                cx,
                                            );
                                            view.sync_color();
                                        }),
                                    ),
                                )
                            },
                        ),
                ),
            )
    }

    fn theme_library(ui: Ui, draft: &Draft, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row(ui, "Terminal themes").child(
                    button(ui, "settings-import-theme", "Import theme…", false)
                        .debug_selector(|| "settings-import-theme".to_owned())
                        .on_click(cx.listener(|view, _, window, cx| view.choose_theme(window, cx))),
                ),
            )
            .when(!draft.edits.themes().is_empty(), |library| {
                library.child(div().flex().flex_wrap().gap_1().children(
                    draft.edits.themes().keys().map(|name| {
                        let id = format!("settings-saved-theme-{}", name.as_str());
                        let name = name.clone();
                        button(ui, id.clone(), name.as_str().to_owned(), false)
                            .debug_selector(move || id)
                            .max_w_full()
                            .tooltip(buttons::tooltip(name.as_str().to_owned().into(), ui))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.choose_saved_theme(&name, window, cx);
                            }))
                    }),
                ))
            })
    }

    fn theme_choices(ui: Ui, draft: &Draft, theme: &Theme, cx: &Context<Self>) -> Div {
        let choices = [
            (ThemeMode::System, "System"),
            (ThemeMode::Light, "Light"),
            (ThemeMode::Dark, "Dark"),
        ];
        row(ui, "Theme").child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(choices.into_iter().map(|(mode, label)| {
                    button(ui, mode.name(), label, theme.selection() == mode)
                        .debug_selector(move || format!("settings-theme-mode-{}", mode.name()))
                        .aria_selected(theme.selection() == mode)
                        .on_click(cx.listener(move |view, _, w, cx| {
                            view.set_theme_mode(Some(mode), w, cx);
                        }))
                }))
                .when(draft.edits.mode.is_some(), |modes| {
                    modes.child(
                        button(ui, "settings-reset-theme", "Reset", false).on_click(
                            cx.listener(|view, _, w, cx| view.set_theme_mode(None, w, cx)),
                        ),
                    )
                }),
        )
    }
}

fn swatch(
    ui: Ui,
    label: &str,
    color: u32,
    selected: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(format!("settings-color-{label}"))
        .role(Role::Button)
        .aria_label(label.to_owned())
        .tab_stop(true)
        .size(px(24.))
        .border_1()
        .border_color(rgb(if selected { ui.focus } else { ui.edge }))
        .rounded_md()
        .p(px(2.))
        .cursor_pointer()
        .focus_visible(|style| style.border_color(rgb(ui.focus)))
        .hover(|style| style.border_color(rgb(ui.accent)))
        .tooltip(buttons::tooltip(
            format!("{label}  {}", hex(color)).into(),
            ui,
        ))
        .on_click(click)
        .child(div().size_full().rounded_sm().bg(rgb(color)))
}
