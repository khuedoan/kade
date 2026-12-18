//! Present typed workspace lists on stdout.

mod table;

use super::targets::resolve_session;
use super::{Destination, print_api, stream};
use anyhow::Result;
use clap::Args;
use kade_protocol::SessionId;
use kade_protocol::api::block::{
    BlockDescriptor, BlockKind, BlockMetadata, MAX_SERVICES, ServiceSpec,
};
use kade_protocol::api::request::{ApiRequest, BlockRequest, SessionRequest};
use kade_protocol::api::session::{MAX_HOSTED_SESSIONS, SessionView};
use kade_protocol::api::window::{MAX_HOSTED_TERMINALS, WindowView};
use std::io::{self, IsTerminal as _};
use std::num::NonZeroU128;

#[derive(Args)]
pub(crate) struct Format {
    /// Print one JSON array of records.
    #[arg(long, conflicts_with = "table")]
    json: bool,
    /// Print a table even when stdout is redirected.
    #[arg(long)]
    table: bool,
}

enum Output {
    Lines,
    Json,
    Table,
}

impl Format {
    fn output(self) -> Output {
        if self.json {
            Output::Json
        } else if self.table || io::stdout().is_terminal() {
            Output::Table
        } else {
            Output::Lines
        }
    }
}

pub(super) fn sessions(destination: &Destination, format: Format) -> Result<()> {
    let request = ApiRequest::Session(SessionRequest::List {
        include_closed: false,
    });
    let output = format.output();
    if matches!(output, Output::Lines) {
        return stream::request(destination, &request);
    }

    let rows = destination
        .request(&request)?
        .rows::<SessionView>(b'm', MAX_HOSTED_SESSIONS)?;
    if matches!(output, Output::Json) {
        return print_api(&rows);
    }
    table::print(
        ["ID", "LABEL"],
        rows.into_iter().map(|row| [row.id.to_string(), row.name]),
    )
}

pub(super) fn windows(
    destination: &Destination,
    session: Option<&str>,
    format: Format,
) -> Result<()> {
    let snapshot = destination.catalog()?.first;
    let sessions = &snapshot.catalog.sessions;
    let scope = session
        .map(|reference| resolve_session(sessions, reference))
        .transpose()?;
    let rows = snapshot
        .windows
        .iter()
        .filter(|row| scope.is_none_or(|id| row.session == Some(id)));

    match format.output() {
        Output::Lines => {
            for row in rows {
                print_api(row)?;
            }
            Ok(())
        }
        Output::Json => print_api(&rows.collect::<Vec<_>>()),
        Output::Table => table::print(
            ["ID", "LABEL", "#", "BLOCKS", "ACTIVE", "SESSION"],
            rows.enumerate()
                .map(|(index, row)| window_row(index, row, sessions)),
        ),
    }
}

pub(super) fn blocks(
    destination: &Destination,
    session: Option<SessionId>,
    format: Format,
) -> Result<()> {
    let request = ApiRequest::Block(BlockRequest::List { session });
    let output = format.output();
    if matches!(output, Output::Lines) {
        return stream::request(destination, &request);
    }

    let rows = destination
        .request(&request)?
        .rows::<BlockDescriptor>(b'm', MAX_HOSTED_TERMINALS + MAX_SERVICES)?;
    if matches!(output, Output::Json) {
        return print_api(&rows);
    }
    table::print(
        ["ID", "LABEL", "KIND", "WINDOW", "PLACEMENT", "SESSION"],
        rows.into_iter().map(block_row),
    )
}

fn window_row(index: usize, row: &WindowView, sessions: &[SessionView]) -> [String; 6] {
    let session = row.session.map_or_else(
        || "-".to_owned(),
        |id| {
            sessions
                .iter()
                .find(|session| session.id == id)
                .map_or_else(|| id.to_string(), |session| session.name.clone())
        },
    );
    [
        row.id.to_string(),
        row.layout.name.clone(),
        (index + 1).to_string(),
        row.layout.blocks.len().to_string(),
        if row.focus.is_active { "*" } else { "-" }.into(),
        session,
    ]
}

fn block_row(row: BlockDescriptor) -> [String; 6] {
    let (label, kind, window) = match row.metadata {
        BlockMetadata::Terminal {
            name,
            label,
            location,
            ..
        } => (
            label.unwrap_or(name),
            BlockKind::Terminal.name().into(),
            location.map(|location| id_suffix(location.window.0)),
        ),
        BlockMetadata::Service(provider) => {
            let kind = match provider {
                ServiceSpec::Filesystem { .. } => BlockKind::Filesystem.name().into(),
                ServiceSpec::DialTunnel { .. } => BlockKind::DialTunnel.name().into(),
                ServiceSpec::ListenTunnel { .. } => BlockKind::ListenTunnel.name().into(),
                ServiceSpec::External { name } => name.as_str().into(),
            };
            ("-".into(), kind, None)
        }
    };
    let placement = if window.is_some() {
        "placed"
    } else {
        "detached"
    };
    [
        id_suffix(row.block.0),
        label,
        kind,
        window.unwrap_or_else(|| "-".into()),
        placement.into(),
        row.session.map_or_else(|| "-".into(), |id| id_suffix(id.0)),
    ]
}

fn id_suffix(id: NonZeroU128) -> String {
    format!("{:08x}", id.get() & u128::from(u32::MAX))
}
