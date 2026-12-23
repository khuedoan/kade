//! Display update status and the actions available in the current phase.

use super::Updates;
use super::workflow::{Input, Phase, Selection};
use crate::components::chrome::Pressable as _;
use crate::settings;
use crate::theme::{Theme, Ui};
use crate::updates::Channel;
use crate::updates::installation::{ChannelRelease, Check, Delivery};
use crate::window::titlebar;
use gpui::prelude::*;
use gpui::{Context, Div, Role, Stateful, Window, div, rgb};

impl Render for Updates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = Theme::default().resolve(settings::system_light(window)).ui;
        let enabled = !self.phase.busy();
        let supported = matches!(self.installation, Ok(Delivery::Installed(_)));
        let daily = if self.preferences.daily {
            "Daily checks on"
        } else {
            "Daily checks off"
        };

        let body = div()
            .id("desktop-updates")
            .debug_selector(|| "desktop-updates".to_owned())
            .on_key_down(|event, window, cx| {
                let key = &event.keystroke;
                if key.key == "tab"
                    && !key.modifiers.control
                    && !key.modifiers.alt
                    && !key.modifiers.platform
                {
                    if key.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.stop_propagation();
                }
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(ui.chrome))
            .text_color(rgb(ui.text))
            .p_5()
            .flex()
            .flex_col()
            .gap_3()
            .when(self.is_personal(), |view| {
                view.child(
                    div()
                        .text_sm()
                        .child("Personal channels check your trusted Git repository."),
                )
            })
            .child(
                div()
                    .text_sm()
                    .child(format!("Channel: {}", self.preferences.channel.label())),
            )
            .child(div().flex().gap_2().children(Channel::ALL.map(|channel| {
                button(
                    channel.file_name(),
                    channel.label(),
                    (enabled && self.preferences.channel != channel)
                        .then_some(Input::Channel(channel)),
                    ui,
                    cx,
                )
            })))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button(
                        "check-updates",
                        "Check now",
                        (supported && enabled).then_some(Input::Check),
                        ui,
                        cx,
                    ))
                    .child(button(
                        "daily-updates",
                        daily,
                        (supported && enabled).then_some(Input::Daily),
                        ui,
                        cx,
                    ))
                    .when(supported, |row| {
                        row.child(button(
                            "copy-cli-path",
                            "Copy CLI path",
                            enabled.then_some(Input::CopyCliPath),
                            ui,
                            cx,
                        ))
                    }),
            )
            .children(self.preference_error.clone())
            .children(self.notice.clone())
            .child(self.status(ui, cx));

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(ui.chrome))
            .text_color(rgb(ui.text))
            .children(titlebar::panel(window, ui, "Updates", |_, window, _| {
                window.remove_window();
            }))
            .child(body)
    }
}

impl Updates {
    fn status(&self, ui: Ui, cx: &Context<Self>) -> Div {
        let status = div().flex().flex_col().gap_2().text_sm();
        match (&self.installation, &self.phase) {
            (Ok(Delivery::External), _) => status
                .child("This installation uses external updates. Update Kade and its CLI with the method you used to install them.")
                .child(button(
                    "installation-guide",
                    "Installation guide",
                    Some(Input::InstallationGuide),
                    ui,
                    cx,
                )),
            (Err(error), _) => {
                status.child(format!("Cannot open the update installation. {error:#}"))
            }
            (Ok(Delivery::Package(package)), Phase::Idle) => status
                .child(package.review())
                .child(button(
                    "enable-updates",
                    "Enable updates…",
                    Some(Input::Confirm(Selection::Enable)),
                    ui,
                    cx,
                )),
            (_, Phase::Idle) => status,
            (_, Phase::Confirming) => status.child("Waiting for confirmation…"),
            (_, Phase::Checking) => status.child("Checking the selected channel…"),
            (_, Phase::Applying) => status.child("Preparing the selected desktop and CLI…"),
            (_, Phase::Failed(error)) => status.child(error.to_owned()),
            (_, Phase::Checked(check)) => {
                checked(status, check, !self.phase.busy(), ui, cx)
            }
        }
    }
}

fn checked(status: Div, check: &Check, enabled: bool, ui: Ui, cx: &Context<Updates>) -> Div {
    let status = status
        .child(format!("Installed release: {}", check.current_label()))
        .when(check.reopen, |status| {
            status.child("Quit and reopen Kade to use the selected release.")
        });

    let channel = match &check.channel {
        Ok(ChannelRelease::Unchecked) => div(),
        Ok(ChannelRelease::Empty) => div().child("The selected channel has no release."),
        Ok(ChannelRelease::Current) => {
            div().child("The selected channel matches the installed release.")
        }
        Ok(ChannelRelease::Older) => {
            div().child("The selected channel is no newer than the installed release.")
        }
        Ok(ChannelRelease::Available(offer)) => div()
            .child(format!("Available: {}", offer.label()))
            .child(button(
                "install-update",
                "Install update…",
                enabled.then_some(Input::Confirm(Selection::Update)),
                ui,
                cx,
            )),
        Err(error) => div().child(format!("Cannot check this channel. {error:#}")),
    };
    let status = status.child(channel);
    match &check.rollback {
        Ok(None) => status,
        Ok(Some(_)) => status.child(button(
            "rollback-update",
            "Restore previous release…",
            enabled.then_some(Input::Confirm(Selection::Rollback)),
            ui,
            cx,
        )),
        Err(error) => status.child(format!("Cannot restore the previous release. {error:#}")),
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    action: Option<Input>,
    ui: Ui,
    cx: &Context<Updates>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .role(Role::Button)
        .aria_label(label)
        .border_1()
        .border_color(rgb(ui.edge))
        .rounded_md()
        .px_2()
        .py_1()
        .child(label)
        .when(action.is_none(), |button| button.text_color(rgb(ui.muted)))
        .when_some(action, |button, action| {
            button
                .cursor_pointer()
                .hover(|style| style.bg(rgb(ui.selection)))
                .on_press(cx.listener(move |view, _, window, cx| {
                    view.input(action, window, cx);
                }))
        })
}
