//! Bind one `AppleScript` launch to the workspace that accepted it.

use kade_client::host::{Host, WindowLaunch};
use kade_client::session::structure::LaunchDirectory;
use kade_protocol::BootId;
use kade_protocol::api::block::{LaunchOptions, Program};
use kade_protocol::api::session::{InitialWindow, SessionView};

pub(super) enum Project {
    New {
        name: Option<String>,
        folder: Option<String>,
        program: Option<Program>,
    },
    Run {
        session: SessionView,
        directory: LaunchDirectory,
        program: Program,
    },
}

pub(super) struct Launch {
    host: Host,
    epoch: BootId,
    project: Project,
}
