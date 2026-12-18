//! Look up an account using the same device identity that opens its workspace.

mod policy;

use self::policy::{AccountName, AccountPolicy, MAX_NAME_LEN, PrivateRoute};
use anyhow::{Context as _, Result, ensure};
use clap::Args;
use kade_client::connection::Destination;
use kade_transport::iroh::listener::Listener;
use kade_transport::iroh::service::Protocol;
use kade_transport::iroh::{
    CloseReason, Connection, Device, EndpointId, OPEN_TIMEOUT, Route, address, runtime,
};
use rustix::process::geteuid;
use std::io::{self, Write as _};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::str::{self, FromStr};
use std::sync::Arc;
use tokio::task::{self, JoinSet};
use tokio::time;

const CONNECTION_LIMIT: usize = 32;

#[derive(Clone)]
pub(crate) struct AccountSelector {
    name: AccountName,
    directory: PrivateRoute,
}

impl FromStr for AccountSelector {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let (name, directory) = value
            .split_once('@')
            .context("Use account:NAME@DIRECTORY_ADDRESS")?;
        Ok(Self {
            name: name.parse()?,
            directory: directory.parse()?,
        })
    }
}

impl AccountSelector {
    pub(crate) fn resolve(&self, device: Arc<Device>) -> Result<Destination> {
        let address = address::parse_ticket(self.directory.ticket())?;
        let route = Route::new(device, address);
        route.device().runtime().block_on(async {
            let reply = time::timeout(OPEN_TIMEOUT, self.lookup(&route))
                .await
                .context("Account directory did not reply in time")??;
            ensure!(!reply.is_empty(), "Account access denied by the directory");
            let route: PrivateRoute = str::from_utf8(&reply)?.parse()?;
            Ok(route.ticket().parse()?)
        })
    }

    async fn lookup(&self, route: &Route) -> Result<Vec<u8>> {
        let connection = route
            .connect(&[], Protocol::AccountDirectory)
            .await
            .context("Cannot connect to the account directory")?;
        let (mut send, mut receive) = connection.open_stream().await?;
        send.write_all(self.name.as_bytes()).await?;
        send.finish()?;
        let reply = receive.read_bounded(address::MAX_TICKET_LEN).await?;
        connection.close(CloseReason::Shutdown);
        Ok(reply)
    }
}

#[derive(Args)]
pub(super) struct Serve {
    /// Read the account routes and allowed devices from this JSON file.
    #[arg(long, value_name = "FILE")]
    accounts: PathBuf,
    /// Bind a specific UDP port. The directory uses direct routes.
    #[arg(long, value_name = "UDP_PORT")]
    port: Option<NonZeroU16>,
}

impl Serve {
    pub(super) fn run(self) -> Result<()> {
        ensure!(
            !geteuid().is_root(),
            "Run the account directory as an unprivileged user"
        );
        AccountPolicy::load(&self.accounts)?;
        runtime()?.block_on(self.serve())
    }

    async fn serve(self) -> Result<()> {
        let stop = super::stop_signal()?;
        tokio::pin!(stop);
        let listener = Listener::bind_directory(self.port, CONNECTION_LIMIT).await?;
        writeln!(io::stdout().lock(), "{}", listener.bootstrap(None)?)?;

        let policy = Arc::new(self.accounts);
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                () = &mut stop => break,
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
                Some(incoming) = listener.accept(), if connections.len() < CONNECTION_LIMIT => {
                    let policy = Arc::clone(&policy);
                    connections.spawn(async move {
                        if let Some(connection) = incoming.authenticate().await {
                            let _result = time::timeout(OPEN_TIMEOUT, answer(&connection, policy)).await;
                            connection.close(CloseReason::Shutdown);
                        }
                    });
                }
            }
        }
        listener.close().await;
        connections.shutdown().await;
        Ok(())
    }
}

async fn answer(connection: &Connection, path: Arc<PathBuf>) -> Result<()> {
    let (mut send, mut receive) = connection.accept_stream().await?;
    let request = receive.read_bounded(MAX_NAME_LEN).await?;
    let name = str::from_utf8(&request)?.parse()?;
    let peer = connection.peer();

    let route = task::spawn_blocking(move || authorized_route(&path, &name, peer)).await?;
    if let Some(route) = route {
        send.write_all(route.ticket().as_bytes()).await?;
    }
    send.finish()?;
    send.acknowledged().await?;
    Ok(())
}

fn authorized_route(path: &Path, name: &AccountName, peer: EndpointId) -> Option<PrivateRoute> {
    match AccountPolicy::load(path) {
        Ok(policy) => policy.route(name, peer).cloned(),
        Err(error) => {
            tracing::warn!(%error, "Account directory denied lookup");
            None
        }
    }
}
