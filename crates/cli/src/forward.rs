//! Own the listeners for one foreground command.

mod registry;

use crate::cli::Selector;
use crate::peer;
use anyhow::{Context as _, Result, ensure};
use clap::{Args, Subcommand};
use kade_client::connection::{Client, ClientPool};
use kade_client::forwarding::{LocalForward, RemoteForward};
use kade_protocol::tunnel::{Bind, Destination, ENDPOINT_LIMIT};
use kade_transport::iroh::runtime;
use registry::{Direction, ForwardId, ForwardInfo, Registration, Registry};
use std::io::{self, Write as _};
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::watch;
use tokio::task::{JoinError, JoinSet};

#[derive(Subcommand)]
pub(super) enum Command {
    /// Run TCP and Unix socket forwards until interrupted.
    New(New),
    /// List this account's foreground forwards.
    List,
    /// Close foreground forwards by ID.
    Close(Close),
}

#[derive(Args)]
pub(super) struct Close {
    /// Full IDs from kade forward list.
    #[arg(required = true, value_name = "FORWARD_ID")]
    ids: Vec<ForwardId>,
}

#[derive(Args)]
#[group(required = true, multiple = true)]
pub(super) struct New {
    /// Listen here and connect to the destination from the host. Repeat for each mapping.
    #[arg(short = 'L', long, value_name = "LISTENER:DESTINATION")]
    local: Vec<Mapping>,
    /// Listen on the host and connect to the destination from here. Repeat for each mapping.
    #[arg(short = 'R', long, value_name = "LISTENER:DESTINATION")]
    remote: Vec<Mapping>,
}

#[derive(Clone)]
struct Mapping {
    bind: Bind,
    destination: Destination,
}

impl FromStr for Mapping {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        ensure!(
            value.len() <= 2 * ENDPOINT_LIMIT + 1,
            "Forward mapping is too long"
        );
        let mut mapping = None;
        for (separator, _) in value.match_indices(':') {
            let (bind, destination) = value.split_at(separator);
            if let (Ok(bind), Ok(destination)) = (bind.parse(), destination[1..].parse()) {
                ensure!(mapping.is_none(), "Ambiguous forward mapping");
                mapping = Some(Self { bind, destination });
            }
        }

        mapping.context("Use LISTENER:DESTINATION with IP:PORT, an absolute socket path, or a loopback listener port. Use brackets around IPv6 addresses and a nonzero port on TCP destinations")
    }
}

enum Forward {
    Local(LocalForward),
    Remote(RemoteForward),
}

impl Forward {
    async fn wait_until(
        self,
        client: &Client,
        stop: impl Future<Output = kade_client::Result<()>>,
    ) -> kade_client::Result<()> {
        match self {
            Self::Local(forward) => forward.wait_until(client, stop).await,
            Self::Remote(forward) => forward.wait_until(client, stop).await,
        }
    }
}

impl Command {
    pub(super) fn run(self, server: Option<Selector>) -> Result<()> {
        match self {
            Self::New(mappings) => mappings.connect(server),
            Self::List => {
                ensure!(
                    server.is_none(),
                    "List foreground forwards without --server"
                );
                let mut output = io::stdout().lock();
                for (id, info) in Registry::open()?.list()? {
                    writeln!(
                        output,
                        "{id}\t{}\t{}\t{}\t{}",
                        info.direction, info.listener, info.destination, info.host
                    )?;
                }
                Ok(output.flush()?)
            }
            Self::Close(Close { ids }) => {
                ensure!(
                    server.is_none(),
                    "Close foreground forwards without --server"
                );
                runtime()?.block_on(Registry::open()?.close(ids))
            }
        }
    }
}

impl New {
    fn connect(self, server: Option<Selector>) -> Result<()> {
        let pool = ClientPool::default();
        let client = match Selector::selected(server)? {
            Some(server @ (Selector::Peer(_) | Selector::Account(_))) => server.open_peer(&pool)?,
            Some(Selector::Local | Selector::Socket(_)) => {
                anyhow::bail!("Select a published host with --server to forward connections")
            }
            None => peer::read_client(&pool)?,
        };
        let result = runtime()?.block_on(self.run(Arc::new(client)));
        pool.close();
        result
    }

    async fn run(self, client: Arc<Client>) -> Result<()> {
        let stopping = super::stop_signal()?;
        tokio::pin!(stopping);
        let mut opened = Vec::new();
        let mut addresses = Vec::new();
        let registry = Registry::open()?;
        let setup = async {
            for (direction, mappings) in [
                (Direction::Local, self.local),
                (Direction::Host, self.remote),
            ] {
                for Mapping { bind, destination } in mappings {
                    let error = format!("Cannot open {direction} forward {bind} to {destination}");
                    let destination_text = destination.to_string();
                    let (bound, forward) = match direction {
                        Direction::Local => {
                            let (bound, forward) = client
                                .forward_endpoint(bind, destination)
                                .await
                                .context(error)?;
                            (bound, Forward::Local(forward))
                        }
                        Direction::Host => {
                            let (bound, forward) = client
                                .reverse_endpoint(bind, destination)
                                .await
                                .context(error)?;
                            (bound, Forward::Remote(forward))
                        }
                    };
                    let info = ForwardInfo {
                        direction,
                        listener: bound.to_string(),
                        destination: destination_text,
                        host: client.target_id().to_string(),
                    };
                    addresses.push(format!("{direction} {bound}"));
                    opened.push((info, forward));
                }
            }
            let registrations = opened
                .iter()
                .map(|(info, _)| registry.register(info))
                .collect::<Result<Vec<_>>>()?;
            announce(&addresses)?;
            Ok(registrations)
        };
        let setup = tokio::select! {
            biased;
            () = &mut stopping => None,
            result = setup => Some(result),
        };

        let (stop, shutdown) = watch::channel(false);
        let mut serving = JoinSet::new();
        let mut result = match setup {
            Some(Ok(registrations)) => {
                for ((_, forward), registration) in opened.into_iter().zip(registrations) {
                    serving.spawn(serve(
                        forward,
                        Arc::clone(&client),
                        registration,
                        shutdown.clone(),
                    ));
                }
                tokio::select! {
                    () = stopping => Ok(()),
                    result = wait_for_forwards(&mut serving) => result,
                }
            }
            failure => {
                for (_, forward) in opened {
                    if let Forward::Remote(forward) = forward {
                        serving.spawn(forward.close());
                    }
                }
                failure.transpose().map(drop)
            }
        };

        stop.send_replace(true);
        while let Some(done) = serving.join_next().await {
            let done = finished(done);
            result = result.and(done);
        }
        result
    }
}

async fn serve(
    forward: Forward,
    client: Arc<Client>,
    registration: Registration,
    mut shutdown: watch::Receiver<bool>,
) -> kade_client::Result<()> {
    forward
        .wait_until(&client, async {
            tokio::select! {
                _ = shutdown.wait_for(|stop| *stop) => Ok(()),
                result = registration.stopping() => Ok(result?),
            }
        })
        .await
}

async fn wait_for_forwards(serving: &mut JoinSet<kade_client::Result<()>>) -> Result<()> {
    while let Some(result) = serving.join_next().await {
        finished(result)?;
    }
    Ok(())
}

fn announce(addresses: &[String]) -> Result<()> {
    let mut output = io::stdout().lock();
    for address in addresses {
        writeln!(output, "{address}")?;
    }
    Ok(output.flush()?)
}

fn finished(result: Result<kade_client::Result<()>, JoinError>) -> Result<()> {
    result??;
    Ok(())
}
