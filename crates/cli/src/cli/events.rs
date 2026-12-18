use super::automation::timeout_ms;
use super::targets::resolve_session;
use super::{Destination, Selector};
use anyhow::{Context as _, Result};
use kade_client::api::read_event;
use kade_protocol::SessionId;
use kade_protocol::api::event::{Event, EventFilter};
use kade_protocol::api::request::{ApiRequest, ServerRequest, SessionRequest};
use kade_protocol::api::session::{MAX_HOSTED_SESSIONS, SessionView};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::io::{self, BufReader, Write};
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::{runtime, time};

#[derive(clap::Args)]
pub(crate) struct Events {
    /// Follow one session by name, ID, or unique ID suffix.
    #[arg(short, long, value_name = "SESSION", conflicts_with = "all")]
    session: Option<String>,
    /// Include all events, including client and terminal events.
    #[arg(long)]
    all: bool,
    /// Write newline-delimited JSON.
    #[arg(long)]
    json: bool,
    /// Limit connection and subscription startup. The live stream has no time limit.
    #[arg(long = "timeout", value_name = "DURATION", value_parser = timeout_ms, default_value = "10s")]
    startup_timeout_ms: u64,
}

#[derive(Deserialize)]
struct EventLine {
    kind: String,
    session: Option<SessionId>,
    previous_session: Option<SessionId>,
    #[serde(flatten)]
    details: Map<String, Value>,
}

enum Reader {
    Started,
    Finished(Result<()>),
}

impl Events {
    pub(super) fn run(self, server: Option<Selector>) -> Result<()> {
        let startup_timeout = Duration::from_millis(self.startup_timeout_ms);
        runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let stop = crate::stop_signal()?;
                let (updates, mut reader) = mpsc::channel(1);
                thread::Builder::new()
                    .name("kade-events".into())
                    .spawn(move || {
                        let result = self.follow(server, &updates);
                        drop(updates.blocking_send(Reader::Finished(result)));
                    })?;

                tokio::select! {
                    biased;
                    () = stop => Ok(()),
                    result = async {
                        let mut update = time::timeout(startup_timeout, reader.recv())
                            .await
                            .context("Timed out starting the workspace event stream")?;
                        loop {
                            match update.context("Workspace event reader stopped")? {
                                Reader::Finished(result) => return result,
                                Reader::Started => update = reader.recv().await,
                            }
                        }
                    } => result,
                }
            })
    }

    fn follow(self, server: Option<Selector>, updates: &mpsc::Sender<Reader>) -> Result<()> {
        let destination = Destination::resolve(server)?;
        let scope = if let Some(reference) = self.session {
            let request = ApiRequest::Session(SessionRequest::List {
                include_closed: true,
            });
            let sessions = destination
                .request(&request)?
                .rows::<SessionView>(b'm', MAX_HOSTED_SESSIONS)?;
            EventFilter::Session(resolve_session(&sessions, &reference)?)
        } else if self.all {
            EventFilter::All
        } else {
            EventFilter::Host
        };
        let request = ApiRequest::Server(ServerRequest::Events { ports: None });
        let stream = destination.request(&request)?.into_stream()?;
        if updates.blocking_send(Reader::Started).is_err() {
            return Ok(());
        }

        let mut reader = BufReader::new(stream.read);
        let mut stdout = io::stdout().lock();
        while let Some(bytes) = read_event(&mut reader)? {
            let event: EventLine = serde_json::from_slice(&bytes)?;
            if !matches!(scope, EventFilter::All)
                && !serde_json::from_slice::<Event>(&bytes).map_or_else(
                    |_| scope.includes_unknown(event.session, event.previous_session),
                    |event| scope.includes(&event),
                )
            {
                continue;
            }
            let result = if self.json {
                write_json(&mut stdout, &bytes)
            } else {
                event.write(&mut stdout)
            };
            if let Err(error) = result.and_then(|()| stdout.flush()) {
                if error.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(error.into());
            }
        }

        drop(writeln!(
            io::stderr().lock(),
            "Workspace event host disconnected"
        ));
        Ok(())
    }
}

impl EventLine {
    fn write(&self, output: &mut impl Write) -> io::Result<()> {
        write!(output, "{}", self.kind.escape_debug())?;
        if let Some(session) = self.session {
            write!(output, " session={session}")?;
        }
        if let Some(session) = self.previous_session {
            write!(output, " previous_session={session}")?;
        }
        for (key, value) in &self.details {
            write!(output, " {}={value}", key.escape_debug())?;
        }
        writeln!(output)
    }
}

fn write_json(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.contains(&b'\n') || bytes.contains(&b'\r') {
        let json: Value = serde_json::from_slice(bytes)?;
        serde_json::to_writer(&mut *output, &json)?;
    } else {
        output.write_all(bytes)?;
    }
    writeln!(output)
}
