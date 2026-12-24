//! The title, session and message share the same leading edge. A changing
//! timestamp can shorten the session line without moving the other labels.

use super::age::Age;
use super::{Report, Section};
use crate::actions::{Command, PaneTarget};
use crate::components::chrome::metrics;
use crate::components::{buttons, chrome};
use crate::hosts::HostViewId;
use crate::theme::{self, Ui};
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, ElementId, FontWeight, Role, Stateful, div, px, rgb, rgba};
use kade_protocol::terminal::Activity;

fn message(activity: Activity, summary: &str) -> (&str, Option<&str>) {
    let Some((state, detail)) = summary.split_once(" · ") else {
        return (caption(activity, summary), None);
    };

    if detail
        .strip_suffix('%')
        .is_some_and(|n| n.parse::<u64>().is_ok())
    {
        return (summary, None);
    }

    (caption(activity, state), Some(detail))
}

fn caption(activity: Activity, label: &str) -> &str {
    if activity == Activity::Blocked && label == "Blocked" {
        "Waiting for you"
    } else {
        label
    }
}

fn pane_subtitle<'a>(heading: &str, pane: &'a str) -> Option<&'a str> {
    let repeated = heading == pane || heading.split(" · ").any(|part| part == pane);
    (!pane.is_empty() && !repeated).then_some(pane)
}

fn line(ui: Ui, label: Div, age: Option<Age>) -> Div {
    div()
        .flex()
        .items_center()
        .w_full()
        .min_w_0()
        .gap(px(metrics::STEP))
        .text_color(rgb(ui.muted))
        .child(label.flex_1().min_w_0().truncate())
        .when_some(age, |line, age| {
            line.child(
                div()
                    .id("report-age")
                    .flex_shrink_0()
                    .text_size(px(metrics::CAPTION))
                    .tooltip(buttons::tooltip(
                        "Time since the last observed change".into(),
                        ui,
                    ))
                    .child(age.text),
            )
        })
}

impl Report {
    fn status(&self, ui: Ui, background: u32) -> Div {
        let shade = rgba((ui.text << 8) | 0x0c);
        let accent = self.indicator.map_or(ui.text, |indicator| {
            theme::readable_accent(
                indicator.color,
                u32::from(rgb(background).blend(shade)) >> 8,
            )
        });

        let (state, detail) = message(self.state, &self.detail);

        div()
            .flex()
            .flex_col()
            .min_w_0()
            .rounded(px(metrics::FIELD_INSET))
            .bg(shade)
            .px(px(metrics::FIELD_INSET))
            .py(px(metrics::STEP))
            .whitespace_normal()
            .child(
                div()
                    .text_color(rgb(accent))
                    .text_ellipsis()
                    .line_clamp(2)
                    .child(state.to_owned()),
            )
            .when_some(detail, |row, message| {
                row.child(
                    div()
                        .text_color(rgb(ui.text))
                        .text_ellipsis()
                        .line_clamp(3)
                        .child(message.to_owned()),
                )
            })
    }

    fn subtitle(&self, section: &Section) -> Option<&str> {
        match section {
            Section::Priority(_) => Some(&self.context),
            Section::Session { .. } => pane_subtitle(&self.title, &self.pane_label),
        }
    }

    pub(super) fn render(
        self,
        ui: Ui,
        section: &Section,
        mut age: Option<Age>,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        use crate::components::chrome::Pressable as _;

        let view = HostViewId::weak(&self.hint.host);
        let selected = self.selected && view == HostViewId::current(cx);
        let background = if selected { ui.selection } else { ui.chrome };
        let status = self.status(ui, background);
        let location = self
            .subtitle(section)
            .map(|text| line(ui, div().child(text.to_owned()), age.take()));

        let host = ElementId::from(("activity-pane", view.key()));
        let target = PaneTarget::Activity {
            host: view,
            address: self.hint.address,
        };
        let hint = self.hint;

        let inset = metrics::TEXT_INSET;
        let vertical = metrics::STEP * 1.5;

        div()
            .id((host, hint.address.to_string()))
            .role(Role::Tab)
            .aria_label(self.title.clone())
            .aria_description(format!("{} · {}", self.location, self.detail))
            .aria_selected(selected)
            .tooltip(move |_, cx| cx.new(|_| hint.clone()).into())
            .cursor_pointer()
            .w_full()
            .min_w_0()
            .flex()
            .flex_shrink_0()
            .px(px(inset))
            .py(px(vertical))
            .gap(px(metrics::tab_label_gap(metrics::TAB_ICON)))
            .my(px(metrics::BORDER))
            .rounded(px(metrics::ICON))
            .when(selected, |row| row.bg(rgb(background)))
            .when(!selected, |row| {
                row.hover(|style| style.bg(rgb(ui.surface)))
            })
            .text_size(px(metrics::CAPTION))
            .line_height(px(metrics::ICON))
            .when_some(self.icon, |row, symbol| {
                row.child(
                    div()
                        .pt(px(vertical))
                        .flex_shrink_0()
                        .child(chrome::tab_icon(ui, symbol)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(line(
                        ui,
                        div()
                            .text_size(px(metrics::LABEL))
                            .text_color(rgb(ui.title))
                            .font_weight(FontWeight::MEDIUM)
                            .child(self.title),
                        age,
                    ))
                    .children(location)
                    .child(status.mt(px(metrics::STEP))),
            )
            .on_press(cx.listener(move |app, _, w, cx| {
                app.run(&Command::FocusPane(target.clone()), w, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use kade_protocol::terminal::Activity;

    #[test]
    fn session_cards_only_add_a_line_for_a_distinct_pane_name() {
        assert_eq!(super::pane_subtitle("Review", "Review"), None);
        assert_eq!(super::pane_subtitle("2 · Main · Review", "Main"), None);
        assert_eq!(super::pane_subtitle("Main build", "Main"), Some("Main"));
    }

    #[test]
    fn a_message_wraps_as_one_block_but_progress_stays_on_one_line() {
        assert_eq!(
            super::message(Activity::Working, "Working · 42%"),
            ("Working · 42%", None)
        );
        assert_eq!(
            super::message(Activity::Blocked, "Blocked · Select a target · Staging"),
            ("Waiting for you", Some("Select a target · Staging"))
        );
        assert_eq!(
            super::message(Activity::Blocked, "Question for you · Ready?"),
            ("Question for you", Some("Ready?"))
        );
    }
}
