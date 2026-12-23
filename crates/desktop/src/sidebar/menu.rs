//! A host name isolates one host. Its trailing check changes one membership.
//! The same menu serves Tabs and Activity and uses the regular palette keys.

use crate::actions::{Command, Page, Palette, SidebarEntry};
use crate::components::buttons;
use crate::components::chrome::{Pressable as _, metrics};
use crate::hosts::HostViewId;
use crate::layout;
use crate::sidebar::filter::{Choice, Filters};
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Role, Stateful, UniformList, Window, div, point, px, rgb};
use kade_config::ActivityGroup;
use std::ops::Range;
use std::sync::Arc;

fn entries(app: &Desktop, cx: &Context<Desktop>) -> Vec<SidebarEntry> {
    let option = |choice, label: &str, icon| SidebarEntry {
        choice,
        label: label.to_owned(),
        icon,
    };

    let mut actions = vec![
        option(Choice::All, "All machines", "layers"),
        option(Choice::Online, "Online machines", "link"),
    ];
    app.for_each_labeled_host(cx, |host, id, label, _| {
        let icon = if host.workspace.host().is_this_computer() {
            "laptop"
        } else {
            "globe"
        };
        actions.push(option(Choice::Only(id), &label, icon));
    });

    if app.machines.activity_sidebar_open(cx) {
        actions.extend([
            option(Choice::Idle, "Show idle processes", "clock"),
            option(
                Choice::Group(ActivityGroup::Session),
                "Group by session",
                "folder",
            ),
            option(
                Choice::Group(ActivityGroup::Priority),
                "Group by priority",
                "star",
            ),
        ]);
    }

    actions
}

pub(super) fn open(app: &mut Desktop, window: &Window, cx: &mut Context<Desktop>) {
    app.workspace.remember_focus(&app.machines, window, cx);
    let viewport = window.viewport_size();
    let left = if app.settings.sidebar_on_right() {
        viewport.width
            - px(layout::logical_pixels(
                app.settings.sidebar_width(&app.machines, cx),
            ))
    } else {
        px(0.)
    };
    let anchor = point(
        left + px(metrics::TEXT_INSET),
        viewport.height - px(2. * metrics::HEADER_CENTER),
    );
    let palette = Palette::new(Page::SidebarOptions {
        anchor,
        entries: entries(app, cx).into(),
    });
    app.overlay
        .open_palette(&mut app.workspace, &mut app.input, palette);
    cx.notify();
}

fn check(ui: Ui, checked: bool) -> Div {
    div()
        .flex_none()
        .size(px(metrics::ICON))
        .when(checked, |slot| {
            slot.child(buttons::icon("check", metrics::ICON, ui.title))
        })
}

fn membership(
    id: HostViewId,
    label: &str,
    checked: bool,
    ui: Ui,
    cx: &Context<Desktop>,
) -> Stateful<Div> {
    let label = format!("Show {label}");
    div()
        .id(("include-host", id.key()))
        .debug_selector(|| "include-host".to_owned())
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_selected(checked)
        .tooltip(buttons::tooltip(format!("{label} · Space").into(), ui))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(metrics::PANE_BUTTON))
        .rounded(px(metrics::STEP))
        .hover(|style| style.bg(rgb(ui.surface)))
        .child(
            div()
                .size(px(metrics::ICON))
                .rounded(px(metrics::STEP))
                .border_1()
                .border_color(rgb(if checked { ui.accent } else { ui.edge }))
                .when(checked, |box_| box_.bg(rgb(ui.accent)))
                .flex()
                .items_center()
                .justify_center()
                .child(check(ui, checked)),
        )
        .on_press(cx.listener(move |app, _, window, cx| {
            app.run(&Command::SidebarOption(Choice::Toggle(id)), window, cx);
        }))
}

fn divider(ui: Ui) -> Div {
    div()
        .absolute()
        .top_0()
        .left(px(metrics::FIELD_INSET))
        .right(px(metrics::FIELD_INSET))
        .h(px(metrics::BORDER))
        .bg(rgb(ui.edge))
}

const fn starts_section(entries: &[SidebarEntry], index: usize) -> bool {
    match entries[index].choice {
        Choice::Only(_) => index > 0 && matches!(entries[index - 1].choice, Choice::Online),
        Choice::Idle | Choice::Group(ActivityGroup::Session) => true,
        _ => false,
    }
}

struct Menu<'sidebar> {
    entries: &'sidebar [SidebarEntry],
    filters: &'sidebar Filters<HostViewId>,
    ui: Ui,
    selection: Option<usize>,
    height: f32,
}

impl Menu<'_> {
    fn row(&self, index: usize, cx: &Context<Desktop>) -> Stateful<Div> {
        let ui = self.ui;
        let entry = &self.entries[index];
        let choice = entry.choice;
        let checked = self.filters.checked(choice);
        let name = if matches!(choice, Choice::Only(_)) {
            format!("Show only {}", entry.label)
        } else {
            entry.label.clone()
        };

        let row = buttons::picker_row(
            ui,
            ("option", index),
            &name,
            self.height,
            Some(index) == self.selection,
        )
        .px(px(metrics::FIELD_INSET))
        .relative()
        .when(starts_section(self.entries, index), |row| {
            row.child(divider(ui))
        })
        .text_size(px(metrics::LABEL))
        .text_color(rgb(ui.title))
        .child(buttons::icon(entry.icon, metrics::ICON, ui.muted))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .child(entry.label.clone()),
        );

        let row = if let Choice::Only(id) = choice {
            row.debug_selector(|| format!("sidebar-option-{index}"))
                .child(membership(id, &entry.label, checked, ui, cx))
        } else {
            row.debug_selector(|| name).aria_selected(checked).child(
                div()
                    .flex_none()
                    .flex()
                    .justify_center()
                    .w(px(metrics::PANE_BUTTON))
                    .child(check(ui, checked)),
            )
        };
        row.on_press(cx.listener(move |app, _, window, cx| {
            app.run(&Command::SidebarOption(choice), window, cx);
        }))
    }
}

pub(crate) fn list(
    entries: Arc<[SidebarEntry]>,
    palette: &Palette,
    selected: Option<usize>,
    height: f32,
    cx: &Context<Desktop>,
) -> UniformList {
    let selection = selected.filter(|_| palette.target.is_some());
    gpui::uniform_list(
        "sidebar-options",
        entries.len(),
        cx.processor(move |app, range: Range<usize>, _, cx| {
            let Some(filters) = app.machines.sidebar_options(cx) else {
                return Vec::new();
            };
            let menu = Menu {
                entries: &entries,
                filters,
                ui: app.settings.ui(),
                selection,
                height,
            };

            range.map(|index| menu.row(index, cx)).collect()
        }),
    )
    .w_full()
    .track_scroll(&palette.scroll)
}
