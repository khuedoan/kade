//! Resolve each command once. Only the invoking workspace can inherit shell variables.

use super::socket_path;
use crate::accounts::AccountSelector;
use anyhow::{Context as _, Result, bail, ensure};
use kade_client::Error;
use kade_client::api::{Response, Subscription, WorkspaceReply};
use kade_client::connection::{Client, ClientPool, Destination as PeerAddress, PeerId, hosts};
use kade_client::host::Host;
use kade_protocol::BlockId;
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::api::request::ApiRequest;
use kade_protocol::api::session::UndoSelector;
use kade_transport::iroh::address;
use std::env;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) enum Destination {
    Local(Host),
    Selected(Host),
}

pub(super) fn connection_error(error: Error) -> anyhow::Error {
    if let Error::Socket(path, cause) = &error
        && matches!(
            cause.kind(),
            ErrorKind::NotFound | ErrorKind::ConnectionRefused
        )
    {
        let advice = format!(
            "Cannot connect to the Kade workspace at {}. Run `kade host` to start the workspace",
            path.display()
        );
        return anyhow::Error::new(error).context(advice);
    }
    error.into()
}

#[derive(Clone)]
pub(crate) enum Selector {
    Local,
    Socket(PathBuf),
    Peer(String),
    Account(AccountSelector),
}

impl FromStr for Selector {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        ensure!(!value.is_empty(), "Specify a host or local");
        if value.eq_ignore_ascii_case("local") {
            return Ok(Self::Local);
        }
        if let Some(socket) = value.strip_prefix("unix://") {
            let path = PathBuf::from(socket);
            ensure!(
                path.is_absolute(),
                "Use an absolute path for a workspace socket"
            );
            return Ok(Self::Socket(path));
        }
        if let Some(account) = value.strip_prefix("account:") {
            return Ok(Self::Account(account.parse()?));
        }
        Ok(Self::Peer(value.to_owned()))
    }
}

impl Selector {
    pub(crate) fn selected(flag: Option<Self>) -> Result<Option<Self>> {
        if flag.is_some() {
            return Ok(flag);
        }
        match env::var("KADE_SERVER") {
            Ok(value) if value.is_empty() => Ok(None),
            Ok(value) => value.parse().map(Some),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(error) => Err(error).context("Cannot read KADE_SERVER"),
        }
    }

    pub(crate) fn open_peer(self, pool: &ClientPool) -> Result<Client> {
        let address = match self {
            Self::Peer(server) => PeerLookup::default().address(&server)?,
            Self::Account(account) => account.resolve(pool.device()?)?,
            Self::Local | Self::Socket(_) => bail!("Select a published host with --server"),
        };
        Ok(pool.open(address)?)
    }
}

pub(crate) fn require_local(server: Option<&Selector>, operation: &str) -> Result<()> {
    ensure!(
        matches!(server, None | Some(Selector::Local)),
        "kade {operation} requires the local workspace. Use --server local"
    );
    Ok(())
}

#[derive(Default)]
pub(crate) struct PeerLookup(Option<Vec<hosts::SavedHost>>);

impl PeerLookup {
    pub(crate) fn address(&mut self, server: &str) -> Result<PeerAddress> {
        if address::contains_ticket(server) {
            let endpoint: PeerAddress = server.parse().context("Invalid Kade host address")?;
            ensure!(
                !endpoint.is_invitation(),
                "Pair with the host before using --server"
            );
            return Ok(endpoint);
        }

        if self.0.is_none() {
            self.0 = Some(hosts::list()?);
        }
        if let Some(host) = hosts::resolve(self.0.as_deref().unwrap_or_default(), server)? {
            return Ok(host.destination()?);
        }
        if let Ok(key) = server.parse::<PeerId>() {
            return Ok(key.as_str().parse()?);
        }
        bail!("Unknown host. Use kade hosts list to check saved labels and keys")
    }
}

impl Destination {
    pub(crate) fn remote(client: Client) -> Self {
        Self::Selected(Host::remote(Arc::new(client)))
    }

    pub(crate) fn resolve(flag: Option<Selector>) -> Result<Self> {
        match Selector::selected(flag)?.unwrap_or(Selector::Local) {
            Selector::Local => Ok(Self::Local(Host::socket(socket_path()?)?)),
            Selector::Socket(path) => Ok(Self::Selected(Host::socket(path)?)),
            server @ (Selector::Peer(_) | Selector::Account(_)) => {
                let client = server.open_peer(&ClientPool::default())?;
                Ok(Self::remote(client))
            }
        }
    }

    pub(super) const fn host(&self) -> &Host {
        match self {
            Self::Local(host) | Self::Selected(host) => host,
        }
    }

    pub(super) const fn uses_local_context(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub(super) fn current_block(&self) -> Result<Option<BlockId>> {
        match self {
            Self::Local(_) => super::targets::current_block(),
            Self::Selected(_) => Ok(None),
        }
    }

    pub(crate) fn catalog(&self) -> Result<Subscription> {
        self.host()
            .catalog_feed(ProtocolPolicy::Compatible)
            .map_err(connection_error)
    }

    pub(crate) fn query(&self, command: &ApiRequest) -> Result<Response> {
        Ok(self.request(command)?.read_all()?)
    }

    pub(super) fn undo(&self, selector: UndoSelector) -> Result<()> {
        let receipt = self
            .host()
            .undo_recent(selector)
            .map_err(connection_error)?;
        super::print_api(&receipt)
    }

    pub(super) fn request<'a>(&self, command: &'a ApiRequest) -> Result<WorkspaceReply<'a>> {
        self.host()
            .streaming_request(command, ProtocolPolicy::Compatible)
            .map_err(connection_error)
    }
}
