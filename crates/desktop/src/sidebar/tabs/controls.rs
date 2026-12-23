use super::sections::Disclosure;
use crate::actions::Command;
use crate::components::buttons;
use crate::components::chrome::metrics;
use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Stateful, px};
use kade_config::commands::Builtin;
use kade_protocol::api::session::SessionView;

pub(super) const ROW_BUTTON: f32 = metrics::TAB_ICON;

pub(super) fn toggle(ui: Ui, disclosure: Disclosure, group: &'static str) -> Stateful<Div> {
    let (icon, label) = match disclosure {
        Disclosure::Collapsed => ("chevron-right", "Expand group"),
        Disclosure::Expanded => ("chevron-down", "Collapse group"),
    };

    buttons::toolbar_button(ui, "toggle-group", icon, label)
        .size(px(ROW_BUTTON))
        .flex_shrink_0()
        .when(matches!(disclosure, Disclosure::Expanded), |button| {
            button
                .opacity(0.)
                .group_hover(group, |style| style.opacity(1.))
        })
}

pub(super) fn add(
    ui: Ui,
    host: HostViewId,
    session: Option<&SessionView>,
    cx: &Context<Desktop>,
) -> Stateful<Div> {
    use crate::components::chrome::Pressable as _;

    let (group, label, action) = session.map_or_else(
        || {
            (
                "host-header",
                "New session".into(),
                Command::Action(Builtin::NewSession),
            )
        },
        |entry| {
            (
                "session-header",
                format!("New tab in {}", entry.name),
                Command::NewSessionTab(entry.id),
            )
        },
    );

    buttons::toolbar_button(ui, "add", "plus", label)
        .size(px(ROW_BUTTON))
        .flex_shrink_0()
        .opacity(0.)
        .group_hover(group, |style| style.opacity(1.))
        .on_press(cx.listener(move |app, _, w, cx| {
            app.focus_in_host(host, w, cx, |app, cx| {
                app.run(&action, w, cx);
                true
            });
        }))
}
