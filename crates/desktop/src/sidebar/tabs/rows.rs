//! Project the visible rows before creating GPUI controls. The projection also
//! gives the scroll handle the selected child's index, including headings and gaps.

use super::sections::{Heading, Mode, Order};
use super::{host, tab};
use crate::components::chrome;
use crate::components::chrome::{ActivityIndicator, metrics};
use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Role, Stateful, div, px, rgb};
use std::borrow::Cow;

#[derive(PartialEq)]
enum Row<'sidebar> {
    Session {
        heading: Heading<'sidebar>,
        summary: Option<(ActivityIndicator, Cow<'sidebar, str>)>,
        separated: bool,
    },
    Tab(tab::Item<'sidebar>),
}

impl Row<'_> {
    fn into_owned(self) -> Row<'static> {
        match self {
            Row::Session {
                heading,
                separated,
                summary,
            } => Row::Session {
                heading: heading.into_owned(),
                summary: summary.map(|(mark, detail)| (mark, Cow::Owned(detail.into_owned()))),
                separated,
            },
            Row::Tab(item) => Row::Tab(item.into_owned()),
        }
    }
}

#[derive(PartialEq)]
struct Group<'sidebar> {
    host: host::Header,
    can_drop: bool,
    add_tab: bool,
    rows: Vec<Row<'sidebar>>,
}

impl Group<'_> {
    fn into_owned(self) -> Group<'static> {
        Group {
            host: self.host,
            can_drop: self.can_drop,
            add_tab: self.add_tab,
            rows: self.rows.into_iter().map(Row::into_owned).collect(),
        }
    }

    fn append(
        &self,
        list: &mut Stateful<Div>,
        start: usize,
        viewport: (i32, i32),
        app: &Desktop,
        cx: &Context<Desktop>,
    ) {
        let id = HostViewId::weak(&self.host.view);
        let ui = self.host.ui;
        let heading = div()
            .id(("sidebar-host", id.key()))
            .pt(px(metrics::STEP / 2.))
            .child(self.host.render(cx));

        list.extend([heading.into_any_element()]);
        for (offset, row) in self.rows.iter().enumerate() {
            let element = match row {
                Row::Session {
                    heading,
                    separated,
                    summary,
                } => heading
                    .render(
                        ui,
                        id,
                        self.add_tab,
                        summary
                            .as_ref()
                            .map(|(mark, detail)| (*mark, detail.as_ref())),
                        cx,
                    )
                    .when(*separated, |header| header.mt(px(metrics::STEP)))
                    .id(("session-scope", start + offset + 1))
                    .when(self.can_drop, |header| {
                        app.session_drop_target(header, &self.host.view, heading.key())
                    }),
                Row::Tab(item) => item.render(&self.host, self.can_drop, viewport, cx),
            };
            list.extend([element.into_any_element()]);
        }
        list.extend([div().h(px(2. * metrics::STEP)).into_any_element()]);
    }

    const fn len(&self) -> usize {
        self.rows.len() + 2
    }
}

#[derive(Default, PartialEq)]
pub(super) struct Rows<'sidebar> {
    groups: Vec<Group<'sidebar>>,
    viewport: (i32, i32),
    count: usize,
    pub(super) active: Option<usize>,
}

impl<'sidebar> Rows<'sidebar> {
    pub(super) fn collect(
        app: &'sidebar Desktop,
        query: &'sidebar str,
        viewport: (i32, i32),
        cx: &'sidebar Context<Desktop>,
    ) -> Self {
        let mut rows = Self {
            viewport,
            ..Self::default()
        };
        app.for_each_sidebar_host(cx, |app, id, label, multiple| {
            rows.append_host(app, id, label, multiple, query, cx);
        });

        rows
    }

    fn append_host(
        &mut self,
        app: &'sidebar Desktop,
        id: HostViewId,
        name: String,
        can_reorder: bool,
        query: &'sidebar str,
        cx: &Context<Desktop>,
    ) {
        let prefs = app.workspace.preferences();
        let mode = Mode::new(
            query,
            prefs.sidebar_host_collapsed,
            &prefs.sidebar_collapsed_sessions,
        );

        let order = prefs.session_scope.map_or(Order::Catalog, Order::Scoped);
        let catalog = app.workspace.catalog().sessions().unwrap_or_default();
        let Some(sections) = mode.sections(&name, catalog, order, || tab::listed(app)) else {
            return;
        };
        let Some(host) = app.machines.host_view(id, cx) else {
            return;
        };

        let current = id == HostViewId::current(cx);
        let mut group = Group {
            host: host::Header::new(app, host.downgrade(), name, can_reorder, mode.disclosure()),
            can_drop: mode.disclosure().is_some(),
            add_tab: app.workspace.catalog().live_sessions().is_some()
                && app.workspace.can_add_tab(),
            rows: Vec::new(),
        };

        for (index, (heading, tabs)) in sections.enumerate() {
            if let Some(heading) = heading {
                group.rows.push(Row::Session {
                    summary: heading
                        .summary(app, group.host.ui)
                        .map(|(mark, detail)| (mark, Cow::Borrowed(detail))),
                    heading,
                    separated: index > 0,
                });
            }

            for row in tabs {
                let selected = current && row.index == Some(app.workspace.tabs().active());
                if selected {
                    self.active = Some(self.count + group.rows.len() + 1);
                }

                group
                    .rows
                    .push(Row::Tab(tab::Item::new(app, row, selected, group.host.ui)));
            }
        }

        self.count += group.len();
        self.groups.push(group);
    }

    pub(super) fn into_owned(self) -> Rows<'static> {
        Rows {
            groups: self.groups.into_iter().map(Group::into_owned).collect(),
            count: self.count,
            viewport: self.viewport,
            active: self.active,
        }
    }

    pub(super) fn render(&self, app: &Desktop, ui: Ui, cx: &Context<Desktop>) -> Stateful<Div> {
        let mut list = chrome::tab_list().size_full().pt_0();
        if let Some(hosts) = app.machines.host_state(cx) {
            list = list.track_scroll(&hosts.tab_scroll);
        }

        let mut start = 0;
        for group in &self.groups {
            group.append(&mut list, start, self.viewport, app, cx);
            start += group.len();
        }

        if self.groups.is_empty() {
            let message = "No matching hosts or tabs";
            list = list.child(
                div()
                    .id("sidebar-filter-status")
                    .role(Role::Status)
                    .aria_label(message)
                    .p_2()
                    .text_sm()
                    .text_color(rgb(ui.muted))
                    .child(message),
            );
        }

        #[cfg(feature = "scene")]
        if let Some(paints) = app.workspace.surface_paints() {
            list = list.child(
                gpui::canvas(|_, _, _| (), move |_, (), _, _| paints.tab_list())
                    .absolute()
                    .inset_0(),
            );
        }

        list
    }
}
