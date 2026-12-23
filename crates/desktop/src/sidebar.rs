//! Each host remembers its tab list and its temporary pane list in Focus Mode.
//! The window owns the scroll handle shared by the host tab lists.

pub(crate) mod filter;
pub(crate) mod resize;

use crate::settings::Settings;
use crate::workspace::WorkspaceView;
use gpui::{Pixels, ScrollEvent, ScrollHandle, TouchPhase, px};
use kade_client::PaneId;
use kade_config::SidebarPosition;
use kade_protocol::WindowId;
use std::time::{Duration, Instant};
