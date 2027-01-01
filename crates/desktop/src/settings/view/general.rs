use super::widgets::{button, group, row};
use super::{SettingsView, matches};
use crate::platform::login::{Preference, Registration, Status};
use crate::theme::Ui;
use anyhow::Result;
use gpui::prelude::*;
use gpui::{Context, Div, Role, Toggled, div, rgb};

pub(super) struct General {
    registration: Option<Box<dyn Registration>>,
    status: Result<Status>,
    error: Option<String>,
}

impl General {
    pub(super) fn new(registration: Result<Box<dyn Registration>>) -> Self {
        let (registration, status) = match registration {
            Ok(service) => {
                let status = service.status();
                (Some(service), status)
            }
            Err(error) => (None, Err(error)),
        };
        Self {
            registration,
            status,
            error: None,
        }
    }

    pub(super) fn refresh(&mut self) {
        if let Some(service) = &self.registration {
            self.status = service.status();
        }
    }

    fn set(&mut self, preference: Preference) {
        let Some(service) = &self.registration else {
            return;
        };
        match service.set(preference) {
            Ok(status) => {
                self.error = None;
                self.status = Ok(status);
            }
            Err(error) => {
                self.error = Some(format!("Cannot change launch at login. {error:#}"));
                self.refresh();
            }
        }
    }

    pub(super) fn form(&self, ui: Ui, cx: &Context<SettingsView>) -> Div {
        let (label, toggled, next, note) = match &self.status {
            Ok(Status::Enabled) => ("On", Toggled::True, Some(Preference::Disabled), None),
            Ok(Status::Disabled) => ("Off", Toggled::False, Some(Preference::Enabled), None),
            #[cfg(target_os = "macos")]
            Ok(Status::RequiresApproval) => (
                "Pending",
                Toggled::Mixed,
                Some(Preference::Disabled),
                Some("Allow Kade in System Settings under General > Login Items.".to_owned()),
            ),
            Err(error) => (
                "Unavailable",
                Toggled::Mixed,
                None,
                Some(format!("{error:#}")),
            ),
        };
        let control = button(
            ui,
            "settings-launch-at-login",
            label,
            toggled == Toggled::True,
        )
        .debug_selector(|| "settings-launch-at-login".to_owned())
        .role(Role::Switch)
        .aria_label("Launch at login")
        .aria_toggled(toggled)
        .when(next.is_none(), |button| {
            button.tab_stop(false).opacity(0.55)
        })
        .when_some(next, |button, preference| {
            button.on_click(cx.listener(move |view, _, _, cx| {
                view.general.set(preference);
                cx.notify();
            }))
        });

        group(ui, "General")
            .child(row(ui, "Launch at login").child(control))
            .child(
                div()
                    .text_color(rgb(ui.muted))
                    .child("Open the Kade desktop when you sign in."),
            )
            .when_some(self.error.as_ref(), |form, error| {
                form.child(
                    div()
                        .id("settings-launch-at-login-error")
                        .debug_selector(|| "settings-launch-at-login-error".to_owned())
                        .text_color(rgb(ui.error))
                        .child(error.clone()),
                )
            })
            .when_some(note, |form, note| {
                form.child(message(
                    note,
                    if next.is_some() { ui.muted } else { ui.error },
                ))
            })
    }
}

fn message(text: String, color: u32) -> impl IntoElement {
    div().text_color(rgb(color)).child(text).into_any_element()
}

impl SettingsView {
    pub(super) fn general_forms(
        &self,
        ui: Ui,
        query: &str,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = Div> {
        let login = (!cfg!(any(target_os = "ios", target_os = "android"))
            && matches(
                query,
                &["General desktop launch at login sign in startup autostart"],
            ))
        .then(|| self.general.form(ui, cx));
        let confirmation = if matches(
            query,
            &["workspace confirm before closing pane tab session"],
        ) {
            self.close_confirmation_form(ui, cx)
        } else {
            None
        };

        let forms = [login, confirmation].into_iter();
        #[cfg(target_os = "macos")]
        let forms = forms.chain([
            if matches(query, &["terminal keyboard option key alt text left right"]) {
                self.option_key_form(ui, cx)
            } else {
                None
            },
        ]);
        forms.flatten()
    }

    #[cfg(target_os = "macos")]
    fn option_key_form(&self, ui: Ui, cx: &Context<Self>) -> Option<Div> {
        use kade_config::key::option::OptionKeyBehavior::{
            Alt, Automatic, LeftAlt, RightAlt, Text,
        };

        let draft = self.draft.as_ref()?;
        let current = draft.option_key();
        let choices = [
            ("settings-option-automatic", "Automatic", Automatic),
            ("settings-option-alt", "Alt", Alt),
            ("settings-option-text", "Text", Text),
            ("settings-option-left-alt", "Left Option as Alt", LeftAlt),
            ("settings-option-right-alt", "Right Option as Alt", RightAlt),
        ]
        .map(|(id, label, behavior)| {
            button(ui, id, label, current == behavior)
                .debug_selector(move || id.to_owned())
                .aria_toggled(if current == behavior {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.change(|edits| edits.option_key = Some(behavior), cx);
                }))
        });

        Some(
            group(ui, "Terminal Option key")
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .flex_wrap()
                        .children(choices)
                        .when(draft.edits.option_key.is_some(), |row| {
                            row.child(
                                button(ui, "settings-option-reset", "Use Lua setting", false)
                                    .debug_selector(|| "settings-option-reset".to_owned())
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.change(|edits| edits.option_key = None, cx);
                                    })),
                            )
                        }),
                )
                .child(div().text_color(rgb(ui.muted)).child(
                    "Automatic sends Alt with U.S. input sources and types text with other input sources.",
                )),
        )
    }

    fn close_confirmation_form(&self, ui: Ui, cx: &Context<Self>) -> Option<Div> {
        use kade_config::CloseConfirmation::{Always, Automatic, Never};

        let draft = self.draft.as_ref()?;
        let current = draft.close_confirmation();
        let choice = |id: &'static str, label, mode| {
            button(ui, id, label, current == mode)
                .debug_selector(move || id.to_owned())
                .aria_toggled(if current == mode {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    if let Some(draft) = &mut view.draft {
                        draft.edits.close_confirmation = Some(mode);
                    }
                    cx.notify();
                }))
        };

        Some(
            group(ui, "Confirm before closing")
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .flex_wrap()
                        .child(choice("settings-close-never", "Never", Never))
                        .child(choice("settings-close-automatic", "Automatic", Automatic))
                        .child(choice("settings-close-always", "Always", Always))
                        .when(draft.edits.close_confirmation.is_some(), |row| {
                            row.child(
                                button(ui, "settings-close-reset", "Use Lua setting", false)
                                    .debug_selector(|| "settings-close-reset".to_owned())
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        if let Some(draft) = &mut view.draft {
                                            draft.edits.close_confirmation = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .child(div().text_color(rgb(ui.muted)).child(
                    "Automatic asks when a pane, tab, or session has a known foreground job.",
                )),
        )
    }
}
