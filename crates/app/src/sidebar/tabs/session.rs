use super::controls;
use super::sections::{Disclosure, Heading};
use crate::actions::{Command, Page, Palette, PaletteItems, SessionMenuAction, SidebarMenu};
use crate::components::buttons;
use crate::components::chrome::{ActivityIndicator, metrics};
use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{
    App, Div, FontWeight, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString, Window,
    div, px, rgb,
};
use kade_protocol::SessionId;
use kade_protocol::api::session::SessionView;
use std::borrow::Cow;

impl SidebarMenu {
    pub(crate) fn items(&self, menu: &Desktop, w: &Window, cx: &App) -> PaletteItems<'static> {
        use SessionMenuAction as Action;

        let (other_host, id) = match self {
            Self::Tools(actions) => {
                return actions
                    .iter()
                    .filter(|(command, ..)| menu.can_run(command, w))
                    .cloned()
                    .collect();
            }
            Self::Session { other_host, id } => (*other_host, *id),
        };
        let owner = match other_host {
            Some(host) => {
                let Some(view) = menu.machines.host_view(host, cx) else {
                    return vec![];
                };
                view.read(cx)
            }
            None => menu,
        };
        if owner.workspace.catalog().session_name(id).is_none() {
            return vec![];
        }
        let scope = if owner.workspace.preferences().session_scope == Some(id) {
            (Action::ShowAll, "Show all tabs")
        } else {
            (Action::ShowOnly, "Show only this session")
        };
        [
            (Action::NewTab, "New tab"),
            (Action::Rename, "Rename session…"),
            scope,
            (Action::Earlier, "Move session up"),
            (Action::Later, "Move session down"),
            #[cfg(target_os = "macos")]
            (Action::CopyLink, "Copy session link"),
            (Action::Remove, "Remove empty session"),
            (Action::Close, "Close session"),
        ]
        .into_iter()
        .filter_map(|(action, label)| {
            let command = action.command(id);
            owner.can_run(&command, w).then(|| {
                let command = other_host.map_or(command, |host| Command::OtherHostSession {
                    host,
                    target: id,
                    action,
                });
                (command, label, "")
            })
        })
        .collect()
    }
}

impl Heading<'_> {
    pub(super) fn into_owned(self) -> Heading<'static> {
        match self {
            Heading::Named(entry, disclosure) => {
                Heading::Named(Cow::Owned(entry.into_owned()), disclosure)
            }
            Heading::Unassigned => Heading::Unassigned,
        }
    }

    pub(super) fn key(&self) -> Option<SessionId> {
        match self {
            Self::Named(entry, _) => Some(entry.id),
            Self::Unassigned => None,
        }
    }

    pub(super) fn summary<'a>(
        &self,
        app: &'a Desktop,
        ui: Ui,
    ) -> Option<(ActivityIndicator, &'a str)> {
        let Self::Named(entry, Some(Disclosure::Collapsed)) = self else {
            return None;
        };
        if !app.settings.config.workspace.tab_indicators {
            return None;
        }
        let report = app.workspace.session_activity(&app.settings, entry.id)?;
        if let Some(mark) = app.settings.tab_activity_indicator(ui, report.state) {
            return Some((mark, report.detail));
        }
        app.workspace.session_unread(entry.id).then_some((
            ActivityIndicator {
                color: ui.title,
                animated: false,
            },
            "Unread",
        ))
    }

    pub(super) fn render(
        &self,
        ui: Ui,
        host: HostViewId,
        can_add: bool,
        summary: Option<(ActivityIndicator, &str)>,
        cx: &Context<Desktop>,
    ) -> Div {
        match self {
            Self::Named(entry, disclosure) => {
                header(ui, host, entry, *disclosure, can_add, summary, cx)
            }
            Self::Unassigned => row(ui).child("No session"),
        }
    }
}

fn row(ui: Ui) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(metrics::BUTTON))
        .pl(px(metrics::TEXT_INSET))
        .text_size(px(metrics::CAPTION))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ui.muted))
}

fn header(
    ui: Ui,
    host: HostViewId,
    entry: &SessionView,
    disclosure: Option<Disclosure>,
    can_add: bool,
    summary: Option<(ActivityIndicator, &str)>,
    cx: &Context<Desktop>,
) -> Div {
    use crate::components::chrome::Pressable as _;

    let session = entry.id;
    let toggle = move |app: &mut Desktop,
                       _: &Option<Point<Pixels>>,
                       _: &mut Window,
                       cx: &mut Context<Desktop>| {
        app.toggle_sidebar_group(host, Some(session), cx);
    };

    let title = SharedString::from(entry.name.clone());

    row(ui)
        .group("session-header")
        .child(
            div()
                .id("session-name")
                .aria_label(title.clone())
                .when_some(summary, |name, (_, detail)| {
                    name.aria_description(detail.to_owned())
                })
                .flex_1()
                .min_w_0()
                .truncate()
                .child(title.clone())
                .tooltip(buttons::tooltip(title, ui))
                .when(disclosure.is_some(), |row| {
                    row.role(Role::Button)
                        .cursor_pointer()
                        .hover(|row| row.text_color(rgb(ui.title)))
                        .on_press(cx.listener(toggle))
                }),
        )
        .when_some(summary, |row, (mark, _)| {
            row.child(mark.dot().mx(px(metrics::STEP)))
        })
        .when(can_add, |row| {
            row.child(controls::add(ui, host, Some(entry), cx))
        })
        .when_some(disclosure, |row, state| {
            row.child(controls::toggle(ui, state, "session-header").on_press(cx.listener(toggle)))
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                let menu = SidebarMenu::Session {
                    other_host: (host != HostViewId::current(cx)).then_some(host),
                    id: session,
                };
                app.workspace.remember_focus(&app.machines, w, cx);
                app.overlay.open_palette(
                    &mut app.workspace,
                    &mut app.input,
                    Palette::new(Page::SidebarActions {
                        anchor: event.position,
                        menu,
                    }),
                );
                cx.notify();
            }),
        )
}
