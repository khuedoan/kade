use super::window::Desktop;
use crate::hosts::{HostDeck, activate};
use crate::settings::Settings;
use crate::workspace::WorkspaceView;
use gpui::{App, Context, Entity, SharedString, SystemNotification};
use kade_client::host::HostActivity;
use kade_config::activity::{self, TERMINAL_NOTIFICATION};
use kade_protocol::api::activity::{HostNotice, PaneActivity};
use kade_protocol::terminal::Activity;
use kade_protocol::{ProcessRef, terminal};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const TAG: &str = "kade-program:";
const NOTIFICATION_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Cooldown {
    Host,
    Blocked(ProcessRef),
    Error(ProcessRef),
}

#[derive(Clone)]
pub(crate) struct ProgramNotices {
    // The notification center can keep alerts after GPUI reuses a window and pane number.
    target: Uuid,
    cooldowns: HashMap<Cooldown, Instant>,
}
