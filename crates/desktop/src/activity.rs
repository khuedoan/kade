//! Follow activity reports for the open picker and activate a pane on its host.

use crate::hosts::HostViewId;
mod panel;

pub(super) use self::panel::ActivityPanel;
use self::panel::Source;
pub(super) use kade_client::host::{ActivityFeed, HostActivity};
