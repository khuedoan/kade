//! Follow activity reports for the open picker and activate a pane on its host.

use crate::hosts::HostViewId;
mod panel;

pub(super) use self::panel::ActivityPanel;
use self::panel::Source;
use super::window::Desktop;
use crate::hosts::Machines;
use gpui::{App, Context, ScrollHandle, Window};
pub(super) use kade_client::host::{ActivityFeed, HostActivity};

impl Machines {
    pub(crate) fn activity_sidebar_open(&self, cx: &App) -> bool {
        self.host_state(cx)
            .is_some_and(|hosts| hosts.activity_scroll.is_some())
    }
}
