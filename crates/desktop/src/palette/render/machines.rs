use super::{Command, Desktop, Page, Palette, buttons};
use crate::actions::{ConnectionEntry, HostAction, Invite};
use crate::components::chrome::Pressable as _;
use crate::hosts::{RemoteView, pairing, saved};
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, Div, RenderImage, Role, Transformation, Window, div, img,
    percentage, px, rgb,
};
use kade_client::connection::hosts::HostKey;
use std::time::{Duration, Instant};

struct ConnectionNotice(String, Ui);

impl Render for ConnectionNotice {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        buttons::tooltip_surface(self.1)
            .max_w((window.viewport_size().width - px(32.)).clamp(px(0.), px(480.)))
            .whitespace_normal()
            .child(self.0.clone())
    }
}

fn spinner(color: u32) -> impl IntoElement {
    buttons::icon("loader-circle", 14., color).with_animation(
        "connection-spinner",
        Animation::new(Duration::from_millis(900))
            .repeat()
            .with_max_fps(30.),
        |icon, turn| icon.with_transformation(Transformation::rotate(percentage(turn))),
    )
}

fn progress(label: &str, color: u32, reduce_motion: bool) -> impl IntoElement {
    let label = label.to_owned();
    div().with_animation(
        "connection-delay",
        Animation::new(Duration::from_millis(200)).with_steps(1),
        move |row, elapsed| {
            if elapsed < 1. {
                return row;
            }
            row.child(
                div()
                    .id("connection-progress")
                    .role(Role::Status)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(!reduce_motion, |row| row.child(spinner(color)))
                    .child(label.clone()),
            )
        },
    )
}

impl Desktop {
    pub(in crate::palette) fn machine_controls(
        &self,
        key: &HostKey,
        index: usize,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let view = self
            .machines
            .remote_view(key.id(), self.workspace.host(), cx);
        let connected = matches!(view, Some(RemoteView::Open(_)));
        let disconnect = key.clone();
        let forget = key.clone();
        let mut controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .text_sm()
            .text_color(rgb(ui.muted));
        if view.is_some() && self.machines.multiple_hosts(cx) {
            controls = controls.child(
                div()
                    .id(("disconnect", index))
                    .role(Role::Button)
                    .aria_label("Disconnect")
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(ui.title)))
                    .child("Disconnect")
                    .on_press(cx.listener(move |app, _, w, cx| {
                        saved::disconnect(app, &disconnect, w, cx);
                    })),
            );
        } else {
            controls =
                controls.child(if connected {
                    "Connected"
                } else if self.overlay.palette.as_ref().is_some_and(|palette| {
                    palette.openable_host(key, &self.machines.access).is_some()
                }) {
                    "Connect"
                } else {
                    "Restricted"
                });
        }
        controls.child(
            div()
                .id(("machine-options", index))
                .role(Role::Button)
                .aria_label("Forget machine…")
                .cursor_pointer()
                .p_1()
                .rounded_sm()
                .hover(|s| s.bg(rgb(ui.edge)))
                .child(buttons::icon("ellipsis", 16., ui.muted))
                .on_press(cx.listener(move |app, _, _, cx| {
                    saved::confirm_forget(app, &forget, cx);
                })),
        )
    }

    pub(super) fn invite_field(
        &self,
        field: Div,
        palette: &Palette,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let invite = palette.page.active_invite();
        let can_show = invite.is_some() && super::qr_size(w).is_some();
        let expanded = can_show && matches!(palette.page, Page::Share { show_qr: true, .. });
        let preview = invite.map_or_else(String::new, Invite::preview);
        field
            .child(buttons::icon("link", 16., ui.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(13.))
                    .truncate()
                    .child(preview),
            )
            .child(
                buttons::pane_button(ui, "copy-invitation", "copy", "Copy code")
                    .when(invite.is_some(), |button| button.aria_description("Enter"))
                    .when(invite.is_none(), |button| {
                        button.opacity(0.4).aria_description("Unavailable")
                    })
                    .when(invite.is_some(), |button| {
                        button.on_press(
                            cx.listener(|app, _, w, cx| app.run(&Command::CopyInvitation, w, cx)),
                        )
                    }),
            )
            .child(
                buttons::pane_button(
                    ui,
                    "toggle-qr",
                    "qr-code",
                    if expanded {
                        "Hide QR code"
                    } else {
                        "Show QR code"
                    },
                )
                .when(!can_show, |button| {
                    button.opacity(0.4).aria_description("Unavailable")
                })
                .when(can_show, |button| {
                    button.on_press(cx.listener(|app, _, _, cx| {
                        if let Some(Page::Share { show_qr, .. }) =
                            app.overlay.palette.as_mut().map(|p| &mut p.page)
                        {
                            *show_qr = !*show_qr;
                            cx.notify();
                        }
                    }))
                }),
            )
    }
}
