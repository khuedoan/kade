//! One JSON interface for local and remote workspaces.

use crate::cli;
#[cfg(feature = "schema")]
use anyhow::Context as _;
use anyhow::Result;
use clap::Subcommand;
#[cfg(feature = "schema")]
use clap::builder::PossibleValuesParser;
use kade_protocol::api::discovery::{WORKSPACE_OPERATIONS, WORKSPACE_PROTOCOL};
use kade_protocol::api::request::ApiRequest;
use serde::Serialize;
use std::io::{self, Write as _};

#[derive(Subcommand)]
pub(super) enum WorkspaceApi {
    /// List the available operations and protocol version.
    Methods,
    /// Print JSON Schema for all workspace requests or one operation.
    #[cfg(feature = "schema")]
    Schema {
        #[arg(value_parser = PossibleValuesParser::new(WORKSPACE_OPERATIONS.iter().copied()))]
        operation: Option<String>,
    },
    #[command(flatten)]
    Workspace(Api),
}

impl WorkspaceApi {
    pub(super) fn run(self, server: Option<cli::Selector>) -> Result<()> {
        match self {
            Self::Methods => {
                cli::require_local(server.as_ref(), "api methods")?;
                print_api(&serde_json::json!({
                "protocol": WORKSPACE_PROTOCOL,
                "operations": WORKSPACE_OPERATIONS
                }))
            }
            #[cfg(feature = "schema")]
            Self::Schema { operation } => {
                cli::require_local(server.as_ref(), "api schema")?;
                print_api(
                    &ApiRequest::schema(operation.as_deref()).context("Missing request schema")?,
                )
            }
            Self::Workspace(action) => action.run(|| cli::Destination::resolve(server)),
        }
    }
}

#[derive(Subcommand)]
pub(super) enum Api {
    /// Send one workspace command.
    Request { command_json: String },
    /// Print the current workspace.
    Catalog,
    /// Print the workspace each time it changes.
    Watch,
}

impl Api {
    pub(super) fn run(self, destination: impl FnOnce() -> Result<cli::Destination>) -> Result<()> {
        if let Self::Request { command_json } = self {
            let command = ApiRequest::from_json(command_json.as_bytes())?;
            return print_api(&destination()?.query(&command)?);
        }

        let mut feed = destination()?.catalog()?;
        print_api(&feed.first)?;
        drop(feed.first);
        if matches!(self, Self::Watch) {
            loop {
                print_api(&feed.updates.snapshot()?)?;
            }
        }
        Ok(())
    }
}

pub(super) fn print_api(record: &impl Serialize) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, record)?;
    writeln!(stdout)?;
    stdout.flush()?;
    Ok(())
}
