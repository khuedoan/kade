use super::host::Header;
use super::minimap::PaneMinimap;
use super::tooltip::TabTooltip;
use crate::actions::Command;
use crate::components::chrome::{ActivityIndicator, Pressable as _, metrics};
use crate::components::{buttons, chrome};
use crate::hosts::HostViewId;
use crate::tabs::drag::{TabDrag, TabTarget};
use crate::tabs::list::ListedTab;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Pixels, Point, Role, SharedString, Stateful, px, rgb};
use kade_client::workspace::directory_detail;
use kade_protocol::WindowId;
use std::borrow::Cow;

pub(super) fn listed(app: &Desktop) -> Vec<ListedTab<'_>> {
    app.workspace
        .listed_tabs(&app.settings, app.workspace.preferences().session_scope)
}

fn options(ui: Ui, icon_slot: bool, menu_target: WindowId, cx: &Context<Desktop>) -> Stateful<Div> {
    buttons::toolbar_button(ui, "tab-options", "ellipsis", "Tab actions")
        .size(px(metrics::TAB_ICON))
        .absolute()
        .when(icon_slot, |button| {
            button
                .left(px(metrics::tab_icon_padding(
                    metrics::TAB_ICON,
                    metrics::BORDER,
                )))
                .rounded(px(metrics::STEP))
                .bg(rgb(ui.selection))
        })
        .when(!icon_slot, |button| button.right(px(metrics::STEP)))
        .opacity(0.)
        .group_hover("workspace-tab", |style| style.opacity(1.))
        .on_press(
            cx.listener(move |app, anchor: &Option<Point<Pixels>>, w, cx| {
                app.workspace.remember_focus(&app.machines, w, cx);
                app.overlay.open_tab_actions(
                    &mut app.workspace,
                    &mut app.input,
                    menu_target,
                    anchor.unwrap_or_else(|| w.mouse_position()),
                );
                cx.notify();
            }),
        )
}

pub(super) fn activity<'a>(
    app: &'a Desktop,
    row: &ListedTab<'_>,
    ui: Ui,
) -> Option<(ActivityIndicator, &'a str)> {
    let report = row
        .index
        .map(|index| {
            app.workspace
                .tab_activity(&app.settings, &app.workspace.tabs()[index])
        })
        .or_else(|| {
            row.hosted
                .map(|tab| app.workspace.hosted_tab_activity(&app.settings, tab))
        })?;

    Some((
        app.settings.tab_activity_indicator(ui, report.state)?,
        report.detail,
    ))
}

#[derive(PartialEq)]
pub(super) struct Item<'tab> {
    target: WindowId,
    label: Cow<'tab, str>,
    path: Option<Cow<'tab, str>>,
    prefix: &'static str,
    symbol: &'static str,
    minimap: Option<PaneMinimap<'tab>>,
    activity: Option<(ActivityIndicator, Cow<'tab, str>)>,
    selected: bool,
    can_close: bool,
    drag: TabDrag,
}

impl<'tab> Item<'tab> {
    pub(super) fn new(app: &'tab Desktop, row: ListedTab<'tab>, selected: bool, ui: Ui) -> Self {
        let tab = row.index.map(|i| &app.workspace.tabs()[i]);
        let activity = activity(app, &row, ui).map(|(mark, detail)| (mark, Cow::Borrowed(detail)));
        let indicators = app.settings.config.workspace.tab_indicators;
        let marks = app.workspace.marks(row.target);
        let prefix = match (indicators && marks.unread, marks.muted) {
            (true, true) => "● Muted · ",
            (true, false) => "● ",
            (false, true) => "Muted · ",
            (false, false) => "",
        };

        let minimap = row
            .hosted
            .filter(|_| app.settings.config.workspace.tab_icons)
            .and_then(|entry| {
                let focus = tab.and_then(|view| {
                    Some(
                        app.workspace
                            .panes()
                            .get(&view.layout.focused()?)?
                            .process?
                            .block,
                    )
                });
                PaneMinimap::new(entry, focus)
            });
        let drag = if row.hosted.is_some() {
            TabDrag::Detach
        } else if app.workspace.tabs().len() > 1 || app.workspace.catalog().can_group_sessions() {
            TabDrag::Reorder
        } else {
            TabDrag::Fixed
        };

        Self {
            target: row.target,
            label: Cow::Borrowed(row.label),
            path: directory_detail(row.label, row.directory)
                .filter(|path| path.trim_end_matches('/').rsplit('/').next() != Some(row.label))
                .map(Cow::Borrowed),
            prefix,
            symbol: chrome::program_icon(row.program, row.label),
            minimap,
            activity,
            selected,
            can_close: app.workspace.can_close_tab(row.target),
            drag,
        }
    }

    pub(super) fn into_owned(self) -> Item<'static> {
        Item {
            target: self.target,
            label: Cow::Owned(self.label.into_owned()),
            path: self.path.map(|text| Cow::Owned(text.into_owned())),
            prefix: self.prefix,
            symbol: self.symbol,
            minimap: self.minimap.map(PaneMinimap::into_owned),
            activity: self
                .activity
                .map(|(mark, detail)| (mark, Cow::Owned(detail.into_owned()))),
            selected: self.selected,
            can_close: self.can_close,
            drag: self.drag,
        }
    }

    pub(super) fn render(
        &self,
        host: &Header,
        can_drop: bool,
        viewport: (i32, i32),
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let ui = host.ui;
        let id = HostViewId::weak(&host.view);
        let current = id == HostViewId::current(cx);
        let target = self.target;
        let selected = self.selected;
        let label = self.label.as_ref();
        let path = self.path.as_deref();
        let activity = self
            .activity
            .as_ref()
            .map(|(mark, detail)| (*mark, detail.as_ref()));

        let icon_slot = host.icons;
        let title = SharedString::from(format!("{}{label}", self.prefix));
        let accessible =
            path.map_or_else(|| title.clone(), |path| format!("{title} {path}").into());
        let tab = TabTarget {
            host: host.view.clone(),
            id: target,
        };
        let hint = TabTooltip(tab.clone());

        let icon = host.icons.then(|| {
            self.minimap
                .as_ref()
                .and_then(|map| map.render(ui, viewport))
                .unwrap_or_else(|| chrome::tab_icon(ui, self.symbol))
        });
        let description = match (&self.minimap, activity) {
            (Some(map), Some((_, detail))) => Some(format!("{} · {detail}", map.description())),
            (Some(map), None) => Some(map.description()),
            (None, detail) => detail.map(|(_, text)| text.to_owned()),
        };
        let row = chrome::tab_row(
            ui,
            title,
            path,
            selected,
            icon,
            activity.map(|(indicator, _)| indicator),
        )
        .id(hint.row_id())
        .group("workspace-tab")
        .relative()
        .when(!icon_slot, |row| {
            row.pr(px(metrics::TAB_ICON + metrics::TEXT_INSET))
        })
        .role(Role::Tab)
        .aria_selected(selected)
        .aria_label(accessible)
        .when_some(description, StatefulInteractiveElement::aria_description)
        .tooltip(move |_, cx| cx.new(|_| hint.clone()).into())
        .cursor_pointer()
        .when(!selected, |row| row.hover(|row| row.bg(rgb(ui.surface))));

        let close = self.can_close.then(|| {
            let name = format!("Close tab {label}");
            let detail = path.map_or_else(
                || host.name.clone(),
                |path| format!("{} · {path}", host.name),
            );
            buttons::toolbar_button(ui, "tab-close", "x", format!("{name} · {detail}"))
                .aria_label(name)
                .aria_description(detail)
                .size(px(metrics::TAB_ICON))
                .flex_shrink_0()
                .opacity(0.)
                .group_hover("workspace-tab", |style| style.opacity(1.))
                .active(|style| style.bg(rgb(ui.edge)))
        });
        let drag = if can_drop { self.drag } else { TabDrag::Fixed };
        tab.bind(row, close, label.to_owned().into(), drag, ui, cx)
            .when(selected, |row| {
                row.child(options(ui, icon_slot, target, cx))
            })
            .on_press_unless(
                drag != TabDrag::Fixed,
                cx.listener(move |app, _, w, cx| {
                    if current {
                        app.run(&Command::OpenTab(target), w, cx);
                    } else {
                        app.workspace.remember_focus(&app.machines, w, cx);
                        app.open_host_tab(id, target, w, cx);
                    }
                }),
            )
    }
}
