//! Decode public links into display actions.

use super::Activate;
use anyhow::{Context as _, Result, bail, ensure};
use gpui::{App, AppContext as _, AsyncApp, Context, Task};
use kade_client::connection::hosts::{self, SavedHost};
use kade_client::connection::{Access, PeerId};
use kade_protocol::{BootId, SessionId};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Link {
    Settings,
    Diagnostics,
    Session(SessionLink),
}

#[derive(Debug, PartialEq, Eq)]
enum Machine {
    Local,
    Saved(PeerId),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SessionLink {
    machine: Machine,
    boot: BootId,
    session: SessionId,
}
