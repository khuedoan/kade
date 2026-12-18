//! Read complete workspace records and stream raw capture bytes as they arrive.

use super::Destination;
use super::targets::TargetError;
use anyhow::{Context as _, Result};
use kade_client::api::Reply;
use kade_protocol::api::activity::{ActivityDecoder, ActivityUpdate};
use kade_protocol::api::block::{BlockStream, TerminalBinding, TerminalInfo};
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, SessionRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{ClosedSession, MAX_HOSTED_SESSIONS, SessionClose, SessionView};
use kade_protocol::names::LookupError;
use kade_protocol::{ProcessRef, frame};
use std::io::{self, Write as _};
use std::process;

pub(super) fn closed_session(destination: &Destination, reference: &str) -> Result<SessionClose> {
    let command = ApiRequest::Session(SessionRequest::Closed { client: None });
    let sessions = destination
        .request(&command)?
        .rows::<ClosedSession>(b'm', MAX_HOSTED_SESSIONS)?;
    let id = match SessionView::resolve(sessions.iter().map(|entry| &entry.session), reference) {
        Err(LookupError::Unknown(_)) => {
            anyhow::bail!("No recent close for this session in the CLI history")
        }
        result => result?,
    };
    sessions
        .into_iter()
        .find(|entry| entry.session.id == id && entry.selection.id == id)
        .map(|entry| entry.selection)
        .context("The host returned a close for a different session")
}

pub(super) fn binding(destination: &Destination, reference: &str) -> Result<TerminalBinding> {
    resolve_terminal(destination, reference, ProtocolPolicy::Exact)
}

pub(super) fn terminal(destination: &Destination, reference: &str) -> Result<ProcessRef> {
    Ok(resolve_terminal(destination, reference, ProtocolPolicy::Compatible)?.process)
}

fn resolve_terminal(
    destination: &Destination,
    reference: &str,
    policy: ProtocolPolicy,
) -> Result<TerminalBinding> {
    let command = ApiRequest::Terminal(TerminalRequest::Resolve {
        name: reference.to_owned(),
    });
    let reply = destination
        .host()
        .streaming_request(&command, policy)
        .map_err(super::destination::connection_error)?;
    Ok(reply
        .read_all()
        .map_err(|error| TargetError::from_terminal_rejection(reference, error))?
        .one()?)
}

pub(super) fn request(destination: &Destination, command: &ApiRequest) -> Result<()> {
    let mut reply = destination.request(command)?;
    if matches!(command, ApiRequest::Block(BlockRequest::Swap { .. })) {
        reply.version()?;
        return Ok(());
    }

    let mut stdout = io::stdout().lock();

    loop {
        match reply.read_next()? {
            Reply::Record(..)
                if matches!(
                    command,
                    ApiRequest::Block(
                        BlockRequest::Stream {
                            request: BlockStream::Read { .. },
                            ..
                        } | BlockRequest::Rename { .. }
                    ) | ApiRequest::Window(
                        WindowRequest::Resize { .. } | WindowRequest::Arrange { .. }
                    )
                ) => {}
            Reply::Record(_, record) => {
                if matches!(
                    command,
                    ApiRequest::Terminal(TerminalRequest::Run { argv: Some(_), .. })
                ) {
                    let terminal: TerminalBinding = serde_json::from_slice(&record)?;
                    stdout.write_all(terminal.name.as_bytes())?;
                } else {
                    stdout.write_all(&record)?;
                }
                stdout.write_all(b"\n")?;
                stdout.flush()?;
            }
            Reply::Output(bytes) => stdout.write_all(&bytes)?,
            Reply::Finished(None) => return Ok(stdout.flush()?),
            Reply::Finished(Some(code)) => {
                stdout.flush()?;
                process::exit(code);
            }
            Reply::TimedOut(reason) => {
                eprintln!("{reason}");
                process::exit(124);
            }
        }
    }
}

pub(super) fn activity(destination: &Destination) -> Result<()> {
    let mut first = Vec::new();
    let mut decoder = ActivityDecoder::subscribe(&mut first)?;
    let mut stream = destination.host().terminal_stream(&first)?;

    loop {
        let (kind, bytes) = frame::read_frame(&mut *stream.read)?;
        if let Some(ActivityUpdate::Report(rows)) = decoder.receive(kind, &bytes)? {
            super::print_api(&rows)?;
        }
    }
}

pub(super) fn list_terminals(destination: &Destination) -> Result<()> {
    let mut terminals: Vec<TerminalInfo> = destination
        .query(&ApiRequest::Terminal(TerminalRequest::List))?
        .one()?;
    terminals.sort_unstable_by(|a, b| a.terminal.name.cmp(&b.terminal.name));
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "name\tpid\tattachments")?;
    for row in terminals {
        writeln!(
            stdout,
            "{}\t{}\t{}",
            row.terminal.name, row.pid, row.attachments
        )?;
    }
    Ok(())
}
