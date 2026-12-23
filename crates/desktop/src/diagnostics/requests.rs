use super::network::Failure;
use super::{Report, line, seconds};
use crate::connection::Host;
use gpui::prelude::*;
use gpui::{Context, Div, Role, Task, div, rgb};
use kade_client::Connection;
use kade_client::host::{LoggedRequest, RequestOutcome};
use kade_config::theme::Ui;
use kade_protocol::BootId;
use std::fmt::Write as _;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    connection: Connection,
    epoch: BootId,
}

impl From<(Connection, BootId)> for Scope {
    fn from((connection, epoch): (Connection, BootId)) -> Self {
        Self { connection, epoch }
    }
}

#[derive(Default)]
pub(super) struct Requests {
    state: State,
    pub(super) failures_only: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Loading {
        _task: Task<()>,
    },
    Loaded(Vec<LoggedRequest>),
    Failed(Failure),
}

impl Requests {
    pub(super) fn reset(&mut self) {
        self.state = State::Idle;
    }

    pub(super) const fn idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    pub(super) const fn loading(&self) -> bool {
        matches!(self.state, State::Loading { .. })
    }

    pub(super) fn can_copy(&self) -> bool {
        matches!(&self.state, State::Loaded(rows) if self.visible(rows).next().is_some())
    }

    pub(super) fn load(&mut self, host: Host, scope: Scope, cx: &Context<Report>) {
        let epoch = scope.epoch;
        let worker = cx.background_spawn(async move { host.request_log(epoch) });
        let task = cx.spawn(async move |report, cx| {
            let result = worker.await;
            let _updated = report.update(cx, |report, cx| {
                if report.state.scope.as_ref() != Some(&scope) {
                    return;
                }

                report.requests.state = match result {
                    Ok(rows) => State::Loaded(rows),
                    Err(error) => State::Failed(Failure::from(&error)),
                };
                cx.notify();
            });
        });
        self.state = State::Loading { _task: task };
    }

    pub(super) fn copy(&self) -> Option<String> {
        let State::Loaded(rows) = &self.state else {
            return None;
        };
        let mut text = String::from("Kade request log (Unix seconds, operation, result)\n");
        for row in self.visible(rows) {
            let at = seconds(row.completed());
            let (operation, result) = labels(row);
            writeln!(text, "{at}\t{operation}\t{result}").expect("write to string");
        }
        Some(text)
    }

    pub(super) fn view(&self, online: bool, ui: Ui) -> Div {
        let message = |text| {
            div().child(
                div()
                    .id("request-status")
                    .role(Role::Status)
                    .aria_label(text)
                    .py_3()
                    .text_color(rgb(ui.muted))
                    .child(text),
            )
        };
        match &self.state {
            State::Idle if !online => message("Connect to the workspace to read its request log."),
            State::Idle => message("Select Refresh to read the request log."),
            State::Loading { .. } => message("Reading the request log…"),
            State::Failed(failure) => div()
                .py_3()
                .child("Cannot read the request log.")
                .child(div().text_color(rgb(ui.muted)).child(failure.label())),
            State::Loaded(rows) if rows.is_empty() => message("No completed requests."),
            State::Loaded(rows) => {
                let mut visible = self.visible(rows).peekable();
                if visible.peek().is_none() {
                    return message("No failed requests.");
                }

                div().children(visible.enumerate().map(|(index, row)| {
                    let (operation, result) = labels(row);
                    line(index, operation, result, row.completed(), ui)
                }))
            }
        }
    }

    fn visible<'a>(
        &self,
        rows: &'a [LoggedRequest],
    ) -> impl Iterator<Item = LoggedRequest> + use<'a> {
        let failed = self.failures_only;
        rows.iter()
            .rev()
            .copied()
            .filter(move |row| !failed || row.outcome() == RequestOutcome::Failed)
    }
}

fn labels(row: LoggedRequest) -> (&'static str, &'static str) {
    let operation = row.operation().unwrap_or("Unknown operation");
    let result = match row.outcome() {
        RequestOutcome::Succeeded => "Succeeded",
        RequestOutcome::Failed => "Failed",
    };
    (operation, result)
}
