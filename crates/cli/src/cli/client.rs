//! Deliver a command to one desktop or ask the host for its client list.

use super::Destination;
use super::action::Action;
use super::targets::Targets;
use anyhow::{Context as _, Result, ensure};
use clap::builder::NonEmptyStringValueParser;
use clap::{Args, Subcommand};
use kade_config::commands::{Invocation, Origin};
use kade_protocol::api::client::ClientAction;
use kade_protocol::api::request::{ApiRequest, ClientRequest};
use std::path::Path;

#[derive(Args)]
pub(crate) struct DesktopTarget {
    /// Select a connected desktop by name.
    #[arg(long, global = true, value_parser = NonEmptyStringValueParser::new())]
    pub(super) client: Option<String>,
}

#[derive(Subcommand)]
pub(crate) enum Desktop {
    /// List connected desktops or send a command to one.
    Client {
        #[command(flatten)]
        destination: DesktopTarget,
        #[command(subcommand)]
        operation: Operation,
    },
    /// Open a host file or an HTTP or HTTPS URL on a desktop.
    Open {
        #[arg(value_name = "URL_OR_FILE")]
        value: String,
        #[command(flatten)]
        destination: DesktopTarget,
    },
    /// Run a configured action with the supplied arguments.
    Action(Action),
}

#[derive(Subcommand)]
pub(crate) enum Operation {
    /// Show connected desktops.
    List,
    /// Run a desktop command by ID. See kade actions.
    Do {
        #[arg(value_name = "ACTION", required = true, num_args = 1.., allow_negative_numbers = true)]
        invocation: Vec<String>,
    },
    /// Focus a placed block.
    FocusBlock { block: String },
    /// Focus a workspace window.
    FocusWindow { window: String },
}

impl Desktop {
    pub(super) fn run(self, host: &Destination) -> Result<()> {
        let command = match self {
            Self::Action(action) => {
                let Some(command) = action.command(host)? else {
                    return Ok(());
                };
                command
            }
            Self::Open { value, destination } => ApiRequest::Client(ClientRequest::Action {
                client: destination.client,
                request: open(host, value)?,
            }),
            Self::Client {
                destination,
                operation,
            } => {
                let client = destination.client;
                let request = match operation {
                    Operation::List => {
                        ensure!(client.is_none(), "Client list does not take a target");
                        return super::stream::request(
                            host,
                            &ApiRequest::Client(ClientRequest::List),
                        );
                    }
                    Operation::Do { invocation } => desktop_command(&invocation.join(" "))?,
                    Operation::FocusBlock { block } => ClientAction::FocusBlock {
                        block: Targets::new(host).block(&block)?,
                    },
                    Operation::FocusWindow { window } => ClientAction::FocusWindow {
                        id: Targets::new(host).window(&window)?,
                    },
                };
                ApiRequest::Client(ClientRequest::Action { client, request })
            }
        };
        super::stream::request(host, &command)
    }
}

pub(super) fn desktop_command(invocation: &str) -> Result<ClientAction> {
    let command = Invocation::parse(invocation)
        .context("Unknown desktop action or invalid arguments. See kade actions")?;
    ensure!(
        command.allows(Origin::Client),
        "This action requires local input"
    );
    Ok(ClientAction::Do {
        name: command.to_string(),
    })
}

fn open(host: &Destination, value: String) -> Result<ClientAction> {
    if value.contains("://") {
        ensure!(
            value.starts_with("http://") || value.starts_with("https://"),
            "Expected an HTTP or HTTPS URL"
        );
        return Ok(ClientAction::OpenUrl { url: value });
    }
    if !host.uses_local_context() {
        ensure!(
            value.starts_with('/'),
            "Use an absolute file path on the selected host"
        );
        return Ok(ClientAction::OpenFile { path: value });
    }
    let path = Path::new(&value)
        .canonicalize()
        .context("Cannot resolve the host file")?;
    ensure!(path.is_file(), "Choose a regular host file");
    Ok(ClientAction::OpenFile {
        path: path
            .to_str()
            .context("Expected a UTF-8 file name")?
            .to_owned(),
    })
}
