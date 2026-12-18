//! Commands for the workspace socket.

mod action;
mod automation;
mod blocks;
mod client;
mod config;
mod control;
mod destination;
mod edit;
mod events;
mod focus;
mod hosts;
mod inspect;
mod keymap;
mod launch;
mod list;
mod lua;
mod server;
mod setup;
mod skill;
mod stream;
mod targets;
mod terminfo;
mod tty;

use crate::api::print_api;
use anyhow::{Context as _, Result};
use clap::Subcommand;
use kade_protocol::api::session::UndoSelector;
use kade_server::StartMode;
use rustix::process;
use std::env;
use std::path::PathBuf;

pub(super) fn socket_path() -> Result<PathBuf> {
    if let Some(socket) = env::var_os("KADE_SOCKET").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(socket));
    }

    let directory =
        kade_paths::workspace_dir().context("Cannot find the private workspace directory")?;
    kade_paths::private_directory(&directory)?;
    Ok(directory.join("tty.sock"))
}

pub(super) use destination::{Destination, PeerLookup, Selector, require_local};
#[cfg(target_os = "linux")]
pub(crate) use server::translate_legacy_install_args;
pub(crate) use targets::TargetError;

#[derive(Subcommand)]
pub(crate) enum Activity {
    /// Print each new activity report.
    Watch,
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// List and manage saved hosts.
    Hosts(hosts::Hosts),
    /// List built-in desktop actions, their labels and client permissions.
    Actions,
    /// Show the effective keyboard shortcuts and modes.
    Keymap { file: Option<PathBuf> },
    /// Check a local file or reload the local host configuration.
    #[command(subcommand)]
    Config(config::ConfigCommand),
    /// Set up the terminal description for this account.
    #[command(subcommand)]
    Terminfo(terminfo::Terminfo),
    /// Start the workspace server.
    Host {
        /// Start the first shell without a session or window.
        #[arg(long)]
        bare: bool,
        /// Start a new OS session without a controlling terminal.
        #[arg(long)]
        detach: bool,
        #[arg(long, hide = true, conflicts_with_all = ["bare", "detach"])]
        desktop: bool,
    },
    /// Stream workspace events as they occur.
    ///
    /// By default, follow session lifecycle events. Use --session to include pane
    /// events for one session. Use --all to include every host event.
    ///
    /// The command flushes each line as it writes the event. The stream ends when
    /// you interrupt the command or the host disconnects.
    Events(events::Events),
    /// Inspect the local server.
    #[command(subcommand)]
    Server(server::Server),
    /// Install or remove agent integrations.
    #[command(subcommand)]
    Skill(skill::Skill),
    #[command(flatten)]
    Workspace(WorkspaceCommand),
}

#[derive(Subcommand)]
pub(super) enum WorkspaceCommand {
    /// Show the host and the IDs of the invoking block, window and session.
    Whoami {
        #[arg(long)]
        json: bool,
    },
    /// List named sessions on the selected host.
    #[command(visible_alias = "ls")]
    List(list::Format),
    /// List the terminals on the host.
    Terminals,
    /// Watch programs running on the host.
    #[command(subcommand)]
    Activity(Activity),
    /// Attach to a running terminal.
    Tty {
        #[arg(default_value = "main")]
        name: String,
    },
    /// Restore the last item closed by this client.
    Undo,
    #[command(flatten)]
    Automation(automation::Automation),
    #[command(flatten)]
    Desktop(client::Desktop),
    /// Move focus by pane, direction or window.
    Focus(focus::Focus),
    /// Manage blocks independently of their placement.
    #[command(subcommand)]
    Block(edit::Block),
    /// Manage named sessions.
    #[command(subcommand)]
    Session(edit::Session),
    /// Create and arrange windows and their blocks.
    #[command(subcommand)]
    Window(edit::Window),
    /// Run a job and print its terminal handle.
    Run(launch::Run),
    /// Run a Lua script against the workspace.
    Lua(lua::Script),
}

impl Command {
    pub(super) fn run(self, server: Option<Selector>) -> Result<()> {
        match self {
            Self::Hosts(action) => {
                require_local(server.as_ref(), "hosts")?;
                action.run()
            }
            Self::Actions => {
                require_local(server.as_ref(), "actions")?;
                keymap::actions()
            }
            Self::Keymap { file } => {
                require_local(server.as_ref(), "keymap")?;
                keymap::show(file.as_deref())
            }
            Self::Config(action) => action.run(server),
            Self::Terminfo(action) => {
                require_local(server.as_ref(), "terminfo")?;
                action.run()
            }
            Self::Skill(action) => {
                require_local(server.as_ref(), "skill")?;
                skill::run(action)
            }
            Self::Server(action) => server::run(action, server),
            Self::Host {
                bare,
                detach,
                desktop,
            } => {
                require_local(Selector::selected(server)?.as_ref(), "host")?;
                if detach || desktop {
                    process::setsid().context("Cannot detach the workspace server")?;
                }
                let mode = if desktop {
                    StartMode::Desktop
                } else if bare {
                    StartMode::Bare
                } else {
                    StartMode::Session
                };
                Ok(kade_server::serve(&socket_path()?, mode)?)
            }
            Self::Events(events) => events.run(server),
            Self::Workspace(command) => command.on(&Destination::resolve(server)?),
        }
    }
}

impl WorkspaceCommand {
    fn on(self, destination: &Destination) -> Result<()> {
        match self {
            Self::Whoami { json } => inspect::whoami(destination, json),
            Self::List(format) => list::sessions(destination, format),
            Self::Terminals => stream::list_terminals(destination),
            Self::Activity(Activity::Watch) => stream::activity(destination),
            Self::Tty { name } => tty::attach(destination, &stream::binding(destination, &name)?),
            Self::Undo => destination.undo(UndoSelector::Latest),
            Self::Desktop(action) => action.run(destination),
            Self::Focus(action) => action.run(destination),
            Self::Block(action) => action.run(destination),
            Self::Session(action) => action.run(destination),
            Self::Window(action) => action.run(destination),
            Self::Run(job) => job.start(destination),
            Self::Automation(action) => stream::request(destination, &action.command(destination)?),
            Self::Lua(script) => lua::run(destination, script),
        }
    }
}
