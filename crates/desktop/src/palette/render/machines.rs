use super::{Command, Desktop, Page, Palette, buttons};
use crate::actions::{ConnectionEntry, HostAction, Invite};
use crate::components::chrome::{Pressable as _, metrics};
use crate::hosts::{RemoteView, pairing, saved};
use crate::settings::Settings;
use crate::theme::Ui;
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt as _, Div, RenderImage, Role, Transformation, Window, div, img,
    percentage, px, rgb,
};
use kade_client::connection::hosts::HostKey;
use std::sync::Arc;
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
                .child(buttons::icon("ellipsis", metrics::ICON, ui.muted))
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
            .child(buttons::icon("link", metrics::ICON, ui.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(metrics::LABEL))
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

    pub(super) fn machine_footer(
        &self,
        palette: &Palette,
        enabled: bool,
        cx: &Context<Self>,
    ) -> Div {
        let sharing = palette.sharing();
        let creating = palette.creating_invite();
        let enabled = if sharing { !creating } else { enabled };
        let (id, label) = if sharing {
            ("regenerate-invitation", "Regenerate")
        } else {
            ("connect-machine", "Connect")
        };
        let ssh_scope = matches!(palette.page, Page::Connect(ConnectionEntry::Ssh))
            .then_some("Grant ongoing shell access and save the host addresses on this device.");
        let busy = palette.connecting();
        let ui = self.settings.ui();
        let message = div().flex_1().min_w_0().text_sm().text_color(rgb(ui.muted));
        let message = if let Page::Share {
            invite: Some(invite),
            ..
        } = &palette.page
        {
            message.child(invite.status(Instant::now()))
        } else if creating {
            message.child(progress(
                "Creating invite code…",
                ui.muted,
                cx.reduce_motion(),
            ))
        } else if let Some(notice) = &palette.notice {
            let tooltip = notice.clone();
            let color = if palette.busy() { ui.muted } else { ui.error };
            message.child(
                div()
                    .id("connection-notice")
                    .role(Role::Status)
                    .aria_label(notice.clone())
                    .text_color(rgb(color))
                    .line_height(px(18.))
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_ellipsis()
                    .tooltip(move |_, cx| cx.new(|_| ConnectionNotice(tooltip.clone(), ui)).into())
                    .child(notice.clone()),
            )
        } else if busy {
            message.child(progress("Connecting…", ui.muted, cx.reduce_motion()))
        } else {
            message.when_some(ssh_scope, |message, scope| {
                message.child(div().whitespace_normal().child(scope))
            })
        };
        let submit = enabled && !sharing;
        let action = buttons::picker_row(ui, id, label, super::PickerRows::ACTION_HEIGHT, submit)
            .when_some(ssh_scope.filter(|_| enabled), |row, scope| {
                row.aria_description(scope)
            })
            .when(busy, |row| row.aria_description("Press Escape to cancel"))
            .when(!enabled && !busy, |row| row.aria_description("Unavailable"))
            .when(!enabled, |row| {
                row.cursor_default().text_color(rgb(ui.muted))
            })
            .text_sm()
            .child(label)
            .child(message)
            .when(submit, |row| row.child(buttons::picker_hint(ui, "↩")))
            .when(enabled, |button| {
                button
                    .cursor_pointer()
                    .on_press(cx.listener(move |app, _, w, cx| {
                        if sharing {
                            if app
                                .overlay
                                .palette
                                .as_ref()
                                .is_some_and(|p| p.sharing() && !p.creating_invite())
                            {
                                app.share_machine(cx);
                                cx.notify();
                            }
                        } else {
                            app.run(&Command::SubmitHostAddress, w, cx);
                        }
                    }))
            });
        div().child(action)
    }

    pub(super) fn scan_button(&self, palette: &Palette, cx: &Context<Self>) -> impl IntoElement {
        let (icon, label) = if palette.scanning() {
            ("x", "Stop scanning")
        } else {
            (
                "scan-qr-code",
                if cfg!(any(target_os = "ios", target_os = "android")) {
                    "Scan QR code"
                } else if cfg!(target_os = "macos") {
                    "Scan QR code (⌘R)"
                } else {
                    "Scan QR code (Ctrl+R)"
                },
            )
        };
        buttons::pane_button(self.settings.ui(), "scan-invite", icon, label).on_press(cx.listener(
            |app, _, window, cx| {
                if cfg!(any(target_os = "ios", target_os = "android")) {
                    window.dismiss_virtual_keyboard();
                }
                app.overlay.toggle_camera(&app.workspace, cx);
                cx.notify();
            },
        ))
    }

    pub(super) fn camera_preview(frame: &Arc<RenderImage>, w: &Window) -> Div {
        let size = w.viewport_size();
        let width = (size.width - px(64.))
            .min((size.height - px(235.)) * (4. / 3.))
            .clamp(px(1.), px(320.));
        div()
            .flex()
            .justify_center()
            .pt_2()
            .child(img(Arc::clone(frame)).w(width).h(width * 0.75))
    }
}

impl WorkspaceView {
    pub(super) fn machine_header(
        &self,
        settings: &Settings,
        palette: &Palette,
        cx: &Context<Desktop>,
    ) -> Option<Div> {
        let (title, labels, second) = match palette.page {
            Page::Connect(ConnectionEntry::Address) => ("Connect to a machine", None, false),
            Page::Connect(_) => (
                "Add a machine",
                (!cfg!(any(target_os = "ios", target_os = "android")))
                    .then_some(["Invite code", "SSH"]),
                matches!(palette.page, Page::Connect(ConnectionEntry::Ssh)),
            ),
            Page::Hosts(HostAction::Open, _) | Page::Devices(_) => (
                "Manage machines",
                self.can_manage_devices()
                    .then_some(["Saved machines", "Paired devices"]),
                matches!(palette.page, Page::Devices(_)),
            ),
            Page::Share { .. } => ("Share this machine", None, false),
            _ => return None,
        };
        let ui = settings.ui();
        let close = buttons::pane_button(ui, "close-machines", "x", "Close").on_press(cx.listener(
            |app, _, _, cx| {
                app.overlay
                    .dismiss_palette(&mut app.workspace, &mut app.input);
                cx.notify();
            },
        ));
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .text_sm()
            .text_color(rgb(ui.title))
            .child(title)
            .child(close);
        Some(
            div()
                .px_3()
                .pt_2()
                .child(heading)
                .when_some(labels, |panel, labels| {
                    let tabs = labels.into_iter().enumerate().map(|(index, label)| {
                        let active = index == usize::from(second);
                        div()
                            .id(label)
                            .role(Role::Button)
                            .aria_label(label)
                            .aria_selected(active)
                            .py_2()
                            .text_sm()
                            .text_color(rgb(if active { ui.title } else { ui.muted }))
                            .border_b_2()
                            .border_color(rgb(if active { ui.title } else { ui.surface }))
                            .child(label)
                            .when(!active && palette.can_switch(), |tab| {
                                tab.cursor_pointer()
                                    .hover(|s| s.text_color(rgb(ui.title)))
                                    .on_press(cx.listener(|app, _, _, cx| {
                                        pairing::switch_tab(app, cx);
                                        cx.notify();
                                    }))
                            })
                    });
                    panel.child(
                        div()
                            .flex()
                            .gap_4()
                            .border_b_1()
                            .border_color(rgb(ui.edge))
                            .children(tabs),
                    )
                }),
        )
    }
}
