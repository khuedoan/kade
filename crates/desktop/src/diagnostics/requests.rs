use super::Report;
use super::network::Failure;
use gpui::prelude::*;
use gpui::{Context, Div, Role, Task, div, rgb};
use kade_client::Connection;
use kade_client::host::{LoggedRequest, RequestOutcome};
use kade_protocol::BootId;
use std::fmt::Write as _;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    connection: Connection,
    epoch: BootId,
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
