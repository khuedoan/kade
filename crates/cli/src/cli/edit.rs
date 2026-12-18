//! Translate CLI edits to a single workspace operation.

use super::targets::Targets;
use super::{Destination, control, launch, list, stream};
use anyhow::{Context as _, Result, ensure};
use clap::{Subcommand, ValueEnum};
use kade_client::api::{close_id, request_id, session_id};
use kade_protocol::api::block::PlacedPane;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, SessionRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{InitialWindow, SessionClose, UndoSelector};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, PanePercent, PanePlacement, SplitAnchor,
    SplitAxis, SplitRatio, SplitResize, SplitSide, WindowCloseGuard,
};
use kade_protocol::terminal::Claim;
use kade_protocol::{ProcessRef, RequestId, SessionId, WindowId};

#[derive(Subcommand)]
pub(crate) enum Session {
    /// List named sessions.
    List(list::Format),
    /// Show the windows and blocks in a session.
    Inspect {
        session: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Create a session and start any initial windows in one operation.
    New {
        name: Option<String>,
        /// Use this session ID for an exact retry.
        #[arg(long)]
        id: Option<SessionId>,
        /// Set an initial terminal or split layout as a JSON object. Repeat for each window.
        #[arg(long = "window", value_name = "JSON", value_parser = initial_window)]
        windows: Vec<InitialWindow>,
    },
    /// Rename a session or rename the current session.
    #[command(allow_missing_positional = true)]
    Rename {
        #[arg(required_unless_present = "current", conflicts_with = "current")]
        id: Option<String>,
        #[arg(long)]
        current: bool,
        name: String,
    },
    /// Delete an empty session.
    Delete { id: String },
    /// Close the session and its windows.
    Close { id: String },
    /// Reopen a closed session.
    Undo { id: String },
    /// Move a session before another session or to the end.
    Order {
        id: String,
        #[arg(long, value_name = "SESSION")]
        before: Option<String>,
    },
}

impl Session {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let mut names = Targets::new(destination);
        let command = match self {
            Self::Inspect { session, json } => {
                return super::inspect::session(destination, session.as_deref(), json);
            }
            Self::List(format) => return list::sessions(destination, format),
            Self::New {
                name,
                id,
                mut windows,
            } => {
                for window in &mut windows {
                    match window {
                        InitialWindow::Terminal { cwd, .. } => {
                            launch::initial_directory(destination, cwd)?;
                        }
                        InitialWindow::Layout { layout, .. } => {
                            launch::initial_directories(destination, layout)?;
                        }
                    }
                }
                let command = ApiRequest::Session(SessionRequest::Create {
                    id: id.unwrap_or_else(session_id),
                    name,
                    initial_windows: windows,
                });
                let receipt = destination.request(&command)?.session_creation()?;
                return super::print_api(&receipt);
            }
            Self::Rename { id, name, .. } => {
                let id = if let Some(id) = id {
                    names.session(&id)?
                } else {
                    let block = destination
                        .current_block()?
                        .context("Run inside a Kade block")?;
                    names
                        .resource(block)?
                        .session
                        .context("The current block belongs to no named session")?
                };
                ApiRequest::Session(SessionRequest::Rename { id, name })
            }
            Self::Delete { id } => ApiRequest::Session(SessionRequest::Delete {
                id: names.session(&id)?,
            }),
            Self::Close { id } => {
                let selection = SessionClose {
                    id: names.session(&id)?,
                    close: close_id(),
                    at: names.snapshot()?.catalog.version,
                };
                destination.host().close_selected_session(selection, None)?;
                return Ok(());
            }
            Self::Undo { id } => {
                let selection = stream::closed_session(destination, &id)?;
                let reply = destination.host().undo_session(selection, None)?;
                return super::print_api(&reply);
            }
            Self::Order { id, before } => ApiRequest::Session(SessionRequest::Move {
                id: names.session(&id)?,
                before: before
                    .as_deref()
                    .map(|target| names.session(target))
                    .transpose()?,
            }),
        };
        stream::request(destination, &command)
    }
}

fn initial_window(value: &str) -> Result<InitialWindow, serde_json::Error> {
    serde_json::from_str(value)
}
