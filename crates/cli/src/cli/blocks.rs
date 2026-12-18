//! Select a resource once, then invoke its provider by block ID.

use super::targets::Targets;
use super::{Destination, list, stream};
use anyhow::{Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use kade_client::api::request_id;
use kade_protocol::SessionId;
use kade_protocol::api::block::external::ExternalFields;
use kade_protocol::api::block::{BlockMethod, BlockStream, LaunchOptions, ServiceSpec};
use kade_protocol::api::request::{ApiRequest, BlockRequest, TerminalRequest};
use std::num::NonZeroU16;
use std::{io, thread};

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Terminal,
    Filesystem,
    DialTunnel,
    ListenTunnel,
}

#[derive(Args)]
pub(crate) struct Provider {
    /// Built-in kind or a name from block types.
    #[arg(long, default_value = "terminal")]
    kind: String,
    /// Absolute host directory for a filesystem.
    #[arg(long, conflicts_with = "port")]
    root: Option<String>,
    /// Host loopback port. Omit to allocate a free port for a local listener.
    #[arg(long)]
    port: Option<NonZeroU16>,
}

impl Provider {
    pub(super) fn create(self, session: Option<SessionId>) -> Result<ApiRequest> {
        let kind = Kind::from_str(&self.kind, false).ok();
        let provider = match (kind, self.root, self.port) {
            (Some(Kind::Terminal), None, None) => {
                return Ok(ApiRequest::Terminal(TerminalRequest::Run {
                    request_id: request_id(),
                    session,
                    argv: None,
                    cwd: None,
                    wait: false,
                    options: LaunchOptions::default(),
                }));
            }
            (Some(Kind::Filesystem), Some(root), None) => ServiceSpec::Filesystem { root },
            (Some(Kind::DialTunnel), None, Some(port)) => ServiceSpec::DialTunnel { port },
            (Some(Kind::ListenTunnel), None, port) => ServiceSpec::ListenTunnel { port },
            (Some(Kind::Terminal), ..) => bail!("A terminal does not take --root or --port"),
            (Some(Kind::Filesystem), ..) => bail!("Specify --root for a filesystem"),
            (Some(Kind::DialTunnel), ..) => bail!("Specify --port for a dial tunnel"),
            (Some(Kind::ListenTunnel), ..) => bail!("A listener does not take --root"),
            (None, None, None) => ServiceSpec::External {
                name: self.kind.parse().map_err(anyhow::Error::msg)?,
            },
            (None, ..) => bail!("An installed provider does not take --root or --port"),
        };
        Ok(ApiRequest::Block(BlockRequest::Create {
            request_id: request_id(),
            session,
            provider,
        }))
    }
}

#[derive(Subcommand)]
pub(crate) enum Operations {
    /// List installed providers, their view types, methods and streams.
    Types,
    /// List live blocks including detached terminals and services.
    List {
        #[arg(long)]
        session: Option<String>,
        #[command(flatten)]
        format: list::Format,
    },
    /// Show the provider, owner and placement of a block.
    Inspect { block: String },
    /// Move a service to a session. Omit the session to ungroup it.
    Assign {
        block: String,
        session: Option<String>,
    },
    /// Call a method on a block.
    Call {
        block: String,
        #[command(subcommand)]
        method: Method,
    },
    /// Read a screen or file, or relay a tunnel on stdin and stdout.
    Stream {
        block: String,
        #[command(subcommand)]
        channel: Channel,
    },
}

#[derive(Subcommand)]
pub(crate) enum Method {
    /// Get the title, working directory and exit code.
    Metadata,
    /// Inspect a path under the filesystem root.
    Stat {
        #[arg(default_value = ".")]
        path: String,
    },
    /// List entries under the filesystem root.
    List {
        #[arg(default_value = ".")]
        path: String,
    },
    /// Show the fixed loopback port.
    Endpoint,
    /// Call a method declared by an installed provider.
    External {
        name: String,
        /// A JSON object with the fields declared by the provider.
        #[arg(long, default_value = "{}")]
        args: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum Channel {
    /// Capture the visible terminal screen.
    Screen,
    /// Read a regular file relative to the filesystem root.
    Read { path: String },
    /// Connect to a dial tunnel.
    Connect,
    /// Accept a connection from a listen tunnel.
    Accept,
}

impl Operations {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let mut names = Targets::new(destination);
        let command = match self {
            Self::Types => ApiRequest::Block(BlockRequest::Types),
            Self::List { session, format } => {
                let session = session.map(|name| names.session(&name)).transpose()?;
                return list::blocks(destination, session, format);
            }
            Self::Inspect { block } => ApiRequest::Block(BlockRequest::Inspect {
                block: names.block(&block)?,
            }),
            Self::Assign { block, session } => ApiRequest::Block(BlockRequest::Assign {
                block: names.block(&block)?,
                session: session.map(|name| names.session(&name)).transpose()?,
            }),
            Self::Call { block, method } => ApiRequest::Block(BlockRequest::Method {
                block: names.block(&block)?,
                request: match method {
                    Method::Metadata => BlockMethod::Metadata,
                    Method::Stat { path } => BlockMethod::Stat { path },
                    Method::List { path } => BlockMethod::List { path },
                    Method::Endpoint => BlockMethod::Endpoint,
                    Method::External { name, args } => BlockMethod::External {
                        name: name.parse().map_err(anyhow::Error::msg)?,
                        args: serde_json::from_str::<ExternalFields>(&args)?,
                    },
                },
            }),
            Self::Stream { block, channel } => ApiRequest::Block(BlockRequest::Stream {
                block: names.block(&block)?,
                request: match channel {
                    Channel::Screen => BlockStream::Screen,
                    Channel::Read { path } => BlockStream::Read { path },
                    Channel::Connect => BlockStream::Connect,
                    Channel::Accept => BlockStream::Accept,
                },
            }),
        };
        if matches!(
            command,
            ApiRequest::Block(BlockRequest::Stream {
                request: BlockStream::Accept | BlockStream::Connect,
                ..
            })
        ) {
            let mut stream = destination.request(&command)?.into_stream()?;
            let mut writer = stream.write;
            thread::Builder::new()
                .name("tunnel stdin".into())
                .spawn(move || io::copy(&mut io::stdin().lock(), &mut writer))?;
            io::copy(&mut stream.read, &mut io::stdout().lock())?;
            return Ok(());
        }
        stream::request(destination, &command)
    }
}
