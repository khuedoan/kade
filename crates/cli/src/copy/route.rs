use super::Files;
use crate::cli::{Destination, PeerLookup, Selector};
use anyhow::{Context as _, Result, bail, ensure};
use kade_client::connection::{Client, ClientPool, Destination as PeerAddress};
use kade_client::files::MAX_BATCH_ITEMS;
use kade_client::host::Host;
use kade_protocol::BlockId;
use kade_transport::iroh::address;
use std::collections::HashMap;
use std::io;
use std::sync::Arc;

pub(super) struct Plan<'a> {
    pub(super) route: Route,
    pub(super) sources: Vec<&'a str>,
    pub(super) path: &'a str,
}

pub(super) enum Route {
    Upload {
        from: Option<Arc<Client>>,
        to: Arc<Client>,
    },
    Download(Origin),
}

pub(super) enum Origin {
    Machine(Arc<Client>),
    Block(Host, BlockId),
}

impl Route {
    pub(super) fn publisher(&self) -> Option<&Client> {
        match self {
            Self::Upload { from, .. } => from.as_deref(),
            Self::Download(Origin::Machine(client)) => Some(client),
            Self::Download(Origin::Block(..)) => None,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Remote<'a> {
    Selected,
    Named(&'a str),
}

fn split(value: &str) -> (Option<Remote<'_>>, &str) {
    match value.split_once(':') {
        Some(("", path)) => (Some(Remote::Selected), path),
        Some((host, path)) if !host.contains(['/', '\\']) => (Some(Remote::Named(host)), path),
        _ => (None, value),
    }
}

pub(crate) enum Selection<'a> {
    Cli(Option<Selector>),
    Lua(&'a Destination),
}

#[derive(Eq, Hash, PartialEq)]
enum Reference {
    Address(String),
    Label(String),
}

struct Resolver<'a> {
    pool: &'a ClientPool,
    selection: Option<Selection<'a>>,
    selected: Option<Arc<Client>>,
    lookup: PeerLookup,
    named: HashMap<Reference, Arc<Client>>,
}

impl Resolver<'_> {
    fn selected_workspace(&mut self) -> Result<Option<Destination>> {
        let selection = self.selection.take().expect("Resolve the selection once");
        let destination = match selection {
            Selection::Lua(destination) => destination.clone(),
            Selection::Cli(flag) => match Selector::selected(flag)?.unwrap_or(Selector::Local) {
                Selector::Local => return Ok(None),
                Selector::Peer(label) => {
                    Destination::Selected(Host::remote(self.open(Remote::Named(&label))?))
                }
                selector @ Selector::Account(_) => {
                    Destination::remote(selector.open_peer(self.pool)?)
                }
                selector @ Selector::Socket(_) => Destination::resolve(Some(selector))?,
            },
        };
        Ok(Some(destination))
    }

    fn block_host(&mut self) -> Result<Host> {
        let destination = match self.selected_workspace()? {
            Some(destination) => destination,
            None => Destination::resolve(Some(Selector::Local))?,
        };
        let (Destination::Selected(host) | Destination::Local(host)) = destination;
        Ok(host)
    }

    fn open(&mut self, remote: Remote<'_>) -> Result<Arc<Client>> {
        if let Remote::Named(label) = remote {
            let key = if address::contains_ticket(label) {
                Reference::Address(label.to_owned())
            } else {
                Reference::Label(label.to_lowercase())
            };
            if let Some(client) = self.named.get(&key) {
                return Ok(Arc::clone(client));
            }

            let client = Arc::new(self.pool.open(self.lookup.address(label)?)?);
            self.named.insert(key, Arc::clone(&client));
            return Ok(client);
        }

        if let Some(client) = &self.selected {
            return Ok(Arc::clone(client));
        }
        let client = match self.selected_workspace()? {
            Some(Destination::Selected(host)) => host
                .remote_client()
                .cloned()
                .context("Select a published host to copy files")?,
            None | Some(Destination::Local(_)) => {
                let address = PeerAddress::read(io::stdin().lock())?;
                ensure!(
                    !address.is_invitation(),
                    "Pair with this host before copying files"
                );
                Arc::new(self.pool.open(address)?)
            }
        };
        self.selected = Some(Arc::clone(&client));

        Ok(client)
    }
}

pub(super) fn resolve<'a>(
    files: &'a Files,
    pool: &ClientPool,
    selection: Selection<'_>,
) -> Result<Plan<'a>> {
    ensure!(
        (1..=MAX_BATCH_ITEMS).contains(&files.source.len()),
        "Select between 1 and {MAX_BATCH_ITEMS} files"
    );
    let (hosts, sources): (Vec<_>, Vec<_>) = files.source.iter().map(|value| split(value)).unzip();
    let (to, path) = split(&files.destination);
    let remote = hosts[0].is_some();
    ensure!(
        hosts.iter().all(|host| host.is_some() == remote),
        "Choose sources on one machine"
    );
    if files.block.is_some() {
        ensure!(
            !files.recursive && to.is_none(),
            "Copy regular files from a block to a local path"
        );
    }
    ensure!(
        !(to == Some(Remote::Selected) && hosts.iter().all(|host| *host == to)),
        "Name at least one host"
    );

    let mut resolver = Resolver {
        pool,
        selection: Some(selection),
        selected: None,
        lookup: PeerLookup::default(),
        named: HashMap::new(),
    };
    let mut from: Option<Arc<Client>> = None;
    for host in hosts.into_iter().flatten() {
        let client = resolver.open(host)?;
        if let Some(first) = &from {
            ensure!(
                first.target_id() == client.target_id(),
                "Choose sources on one machine"
            );
        } else {
            from = Some(client);
        }
    }

    let route = match (files.block, from, to) {
        (Some(block), from, _) => {
            let host = match from {
                Some(client) => Host::remote(client),
                None => resolver.block_host()?,
            };
            Route::Download(Origin::Block(host, block))
        }
        (None, from, Some(to)) => Route::Upload {
            from,
            to: resolver.open(to)?,
        },
        (None, Some(from), None) => Route::Download(Origin::Machine(from)),
        (None, None, None) => bail!("Specify a host with HOST:"),
    };
    Ok(Plan {
        route,
        sources,
        path,
    })
}
