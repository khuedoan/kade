//! Show the selected hosts in a single list, grouped by priority or session.

use crate::hosts::HostViewId;
mod age;
mod card;
mod reports;
mod tooltip;

use crate::window::Desktop;

use self::age::Age;
use self::tooltip::ActivityTooltip;
use crate::components::chrome::{ActivityIndicator, metrics};
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Div, FontWeight, Role, ScrollHandle, SharedString, Stateful, Window, div, px, rgb};
use kade_config::ActivityGroup;
use kade_protocol::terminal::Activity;
use std::time::Instant;

struct Report {
    hint: ActivityTooltip,
    title: String,
    pane_label: String,
    location: String,
    context: SharedString,

    detail: String,
    state: Activity,
    changed: Option<Instant>,

    indicator: Option<ActivityIndicator>,
    icon: Option<&'static str>,
    selected: bool,
}

#[derive(PartialEq, Eq)]
enum Section {
    Priority(Activity),
    Session {
        host: HostViewId,
        name: SharedString,
    },
}

impl Section {
    fn heading(&self, ui: Ui, indicator: Option<ActivityIndicator>) -> Stateful<Div> {
        let (label, dot) = match self {
            Self::Priority(state) => {
                let name = match state {
                    Activity::Blocked => "Blocked",
                    Activity::Error => "Failed",
                    Activity::Working => "Working",
                    Activity::Done => "Done",
                    Activity::Idle => "Idle",
                };
                (SharedString::from(name), indicator)
            }
            Self::Session { name, .. } => (name.clone(), None),
        };

        div()
            .id((gpui::ElementId::from("activity-section"), label.clone()))
            .debug_selector(|| format!("activity-section-{label}"))
            .role(Role::Heading)
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(px(metrics::STEP))
            .px(px(metrics::TEXT_INSET))
            .h(px(metrics::HEADER_HEIGHT))
            .text_size(px(metrics::CAPTION))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(ui.muted))
            .child(div().min_w_0().truncate().child(label))
            .when_some(dot, |row, indicator| row.child(indicator.dot()))
    }
}

fn message(ui: Ui, label: &'static str) -> Stateful<Div> {
    div()
        .id(label)
        .debug_selector(|| label.to_owned())
        .role(Role::Status)
        .aria_label(label)
        .px(px(metrics::TEXT_INSET))
        .py(px(2. * metrics::STEP))
        .text_size(px(metrics::LABEL))
        .text_color(rgb(ui.muted))
        .child(label)
}

impl Desktop {
    pub(super) fn activity_sidebar(
        &self,
        ui: Ui,
        scroll: &ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(filters) = self.machines.sidebar_options(cx) else {
            return div();
        };

        let (rows, notice) = self.activity_reports(ui, filters, cx);
        let mut list = div()
            .id("sidebar-activity")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .px(px(metrics::TEXT_INSET));

        if rows.is_empty() {
            let empty = match notice {
                Some(message) => message,
                None if filters.filters_activity() => "No activity matches these filters",
                None => "No processes are reporting activity",
            };
            list = list.flex().items_center().justify_center().child(
                message(ui, empty)
                    .max_w(px(10. * metrics::LABEL))
                    .text_center()
                    .whitespace_normal(),
            );
        } else if let Some(notice) = notice {
            list = list.child(message(ui, notice));
        }

        let now = cx.background_executor().now();
        let mut next = None;
        let mut previous = None;

        for row in rows {
            let section = match filters.group() {
                ActivityGroup::Priority => Section::Priority(row.state),
                ActivityGroup::Session => Section::Session {
                    host: HostViewId::weak(&row.hint.host),
                    name: row.context.clone(),
                },
            };
            if previous.as_ref() != Some(&section) {
                list = list.child(section.heading(ui, row.indicator));
            }

            let age = row.changed.map(|time| Age::at(time, now));
            if let Some(age) = &age {
                next = Some(next.map_or(age.next, |deadline: Instant| deadline.min(age.next)));
            }

            list = list.child(row.render(ui, &section, age, cx));
            previous = Some(section);
        }

        if let Some(deadline) = next {
            age::refresh_at(deadline, window, cx);
        }

        div().flex().flex_col().flex_1().min_h_0().child(list)
    }
}
