//! Manage a local host and report workspace diagnostics.

pub(super) mod local;
mod service;

#[cfg(target_os = "linux")]
pub(crate) use service::translate_legacy_install_args;

use anyhow::{Context as _, Result, bail};
use kade_client::{Error, api};
use kade_protocol::BootId;
use kade_protocol::api::discovery::{ProtocolPolicy, WORKSPACE_PROTOCOL, WorkspaceProtocol};
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::request::{ApiRequest, ServerRequest};
use kade_protocol::api::server::{HostBuild, RequestRecord, ServerInfo};
use kade_transport::local as transport;
use kade_transport::local::UnixStream;
use kade_transport::policy::{DevicePolicy, Feature};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::net::{self, AddressFamily, SocketAddrUnix, SocketType};
use serde::Serialize;
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);

struct DiagnosticStream {
    stream: UnixStream,
    deadline: Instant,
}

impl DiagnosticStream {
    fn connect(path: &Path, deadline: Instant) -> io::Result<Self> {
        let socket = net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
        fcntl_setfd(&socket, FdFlags::CLOEXEC)?;
        let connection = Self {
            stream: socket.into(),
            deadline,
        };

        // Linux uses the send timeout while waiting for a free listener slot.
        connection
            .stream
            .set_write_timeout(Some(connection.remaining()?))?;
        let address = transport::address(path)?;
        net::connect(&connection.stream, &SocketAddrUnix::new(address.as_ref())?)?;

        Ok(connection)
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|time| !time.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

impl Read for DiagnosticStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.stream.set_read_timeout(Some(self.remaining()?)) {
            // macOS rejects a new timeout once the peer has closed. Buffered data remains.
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        (&self.stream).read(buf)
    }
}

impl Write for DiagnosticStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        (&self.stream).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&self.stream).flush()
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Connected,
    Compatible,
    Offline,
    Unresponsive,
    InvalidResponse,
    Incompatible,
}

impl State {
    const fn advice(self) -> Option<&'static str> {
        match self {
            Self::Connected | Self::Compatible => None,
            Self::Offline => Some(
                "Cannot connect. Check KADE_SOCKET or XDG_RUNTIME_DIR and start the host with 'kade host'",
            ),
            Self::Unresponsive => Some("The host did not reply in time. Check the host service"),
            Self::InvalidResponse => {
                Some("Invalid workspace reply. Check that KADE_SOCKET points to a Kade host")
            }
            Self::Incompatible => Some(
                "Incompatible workspace protocol. Use a client that supports the host protocol",
            ),
        }
    }

    fn failure(error: &io::Error, fallback: Self) -> Self {
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::Unresponsive,
            _ => fallback,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Audience {
    Local,
    Export,
}

#[derive(Serialize)]
struct Report {
    state: State,
    client_version: &'static str,
    client_protocol: u16,

    protocol: Option<u16>,
    host_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    epoch: Option<BootId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    logs: Option<Vec<RequestRecord>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    advice: Option<&'static str>,
}

impl Report {
    const fn new(state: State) -> Self {
        Self {
            state,
            client_version: env!("CARGO_PKG_VERSION"),
            client_protocol: WORKSPACE_PROTOCOL,

            protocol: None,
            host_version: None,
            host_name: None,
            epoch: None,
            source: None,

            logs: None,
            advice: state.advice(),
        }
    }

    fn identify(
        &mut self,
        name: Option<String>,
        epoch: BootId,
        build: HostBuild,
        audience: Audience,
    ) {
        if audience == Audience::Local {
            self.host_name = name;
            self.epoch = Some(epoch);
            self.source = build.source;
        }

        self.host_version = Some(build.version).filter(|version| {
            audience == Audience::Local
                || (version.split('.').count() == 3
                    && version.split('.').all(|part| part.parse::<u32>().is_ok()))
        });
    }
}

fn logs((read, write): &mut (DiagnosticStream, DiagnosticStream)) -> Result<Vec<RequestRecord>> {
    let command = ApiRequest::Server(ServerRequest::Logs);
    let reply = api::request(read, write, &command)?;
    reply
        .records
        .into_iter()
        .map(|record| Ok(serde_json::from_value(record)?))
        .collect()
}

type DiagnosticLink = (DiagnosticStream, DiagnosticStream);

fn discover(
    deadline: Instant,
) -> Result<(DiagnosticLink, WorkspaceProtocol, ServerInfo), (State, Option<u16>)> {
    let path = super::socket_path().map_err(|_| (State::Offline, None))?;
    api::open_workspace(
        |first| {
            let mut write = DiagnosticStream::connect(&path, deadline)
                .map_err(|error| Error::Socket(path.clone(), error))?;
            write.write_all(first)?;
            let read = DiagnosticStream {
                stream: write.stream.try_clone()?,
                deadline,
            };
            Ok((read, write))
        },
        ProtocolPolicy::Compatible,
        None,
        None,
    )
    .map_err(|error| match error {
        Error::Discovery(WorkspaceError::Incompatible(protocol)) => {
            (State::Incompatible, Some(protocol))
        }
        Error::Socket(_, error) => (State::failure(&error, State::Offline), None),
        Error::Io(error) | Error::Discovery(WorkspaceError::Io(error)) => {
            (State::failure(&error, State::InvalidResponse), None)
        }
        _ => (State::InvalidResponse, None),
    })
}

#[derive(clap::Subcommand, PartialEq, Eq)]
pub(crate) enum Server {
    /// Show the administrator restrictions on this computer.
    DevicePolicy {
        #[arg(long)]
        json: bool,
    },
    /// Start the local workspace in the background.
    Start,
    /// Save and stop the local workspace.
    Stop {
        /// Stop only if the workspace has no work or connected clients.
        #[arg(long)]
        if_idle: bool,
    },
    /// Install startup for this account.
    Install(service::InstallOptions),
    #[cfg(target_os = "linux")]
    #[command(subcommand, hide = true)]
    InstallStage(service::InstallStage),
    /// Remove startup for this account.
    Uninstall(service::Options),
    /// Report the local host status.
    Status,
    /// Exit with an error if the workspace is unavailable.
    Check,
    /// Print recent request metadata.
    Logs,
    /// Print a diagnostic report for sharing.
    Diagnose,
}

pub(super) fn run(action: Server, server: Option<super::Selector>) -> Result<()> {
    if let Server::Install(options) = action {
        return options.run(server);
    }
    super::require_local(super::Selector::selected(server)?.as_ref(), "server")?;
    match action {
        Server::Start => return local::Workspace::try_new(super::socket_path()?)?.start(),
        Server::Stop { if_idle } => {
            return local::Workspace::try_new(super::socket_path()?)?.stop(if_idle);
        }
        #[cfg(target_os = "linux")]
        Server::InstallStage(stage) => return stage.run(),
        Server::Uninstall(options) => return options.uninstall(),
        _ => (),
    }
    if let Server::DevicePolicy { json } = action {
        let policy = DevicePolicy::load()?;
        if json {
            return super::print_api(&policy);
        }
        for (name, feature) in [
            ("Remote access", Feature::RemoteAccess),
            ("Pairing", Feature::Pairing),
            ("Public discovery", Feature::PublicDiscovery),
        ] {
            match policy.require(feature) {
                Ok(()) => println!("{name}\tAllowed by policy"),
                Err(error) => println!("{name}\t{error}"),
            }
        }
        return Ok(());
    }
    let audience = if action == Server::Diagnose {
        Audience::Export
    } else {
        Audience::Local
    };

    let deadline = Instant::now() + TIMEOUT;
    let report = match discover(deadline) {
        Err((state, protocol)) => Report {
            protocol,
            ..Report::new(state)
        },
        Ok((mut stream, protocol, info)) => {
            if action == Server::Logs {
                return super::print_api(&logs(&mut stream)?);
            }

            let state = match protocol {
                WorkspaceProtocol::Current => State::Connected,
                WorkspaceProtocol::V23 | WorkspaceProtocol::V26 | WorkspaceProtocol::V27 => {
                    State::Compatible
                }
            };
            let mut report = Report::new(state);
            report.protocol = Some(info.protocol);
            report.identify(info.host_name, info.epoch, info.host_build, audience);

            if audience == Audience::Export {
                report.logs = logs(&mut stream).ok();
            }

            report
        }
    };

    if action == Server::Logs {
        bail!("{}", report.advice.context("Host logs unavailable")?);
    }

    super::print_api(&report)?;
    if action == Server::Check
        && let Some(advice) = report.advice
    {
        bail!("{advice}");
    }

    Ok(())
}
