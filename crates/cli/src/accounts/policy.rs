//! Validate the operator's account routes and device grants.

use anyhow::{Context as _, Result, ensure};
use kade_transport::iroh::{EndpointId, address};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Read as _;
use std::path::Path;
use std::str::{self, FromStr};

pub(super) const MAX_NAME_LEN: usize = 64;
const MAX_POLICY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) struct AccountName(String);

impl FromStr for AccountName {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        ensure!(
            value.len() <= MAX_NAME_LEN
                && value
                    .bytes()
                    .next()
                    .is_some_and(|first| first.is_ascii_lowercase() || first == b'_')
                && value.bytes().all(|byte| byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'_' | b'-')),
            "Invalid account name"
        );
        Ok(Self(value.to_owned()))
    }
}

impl AccountName {
    pub(super) const fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

#[derive(Clone)]
pub(super) struct PrivateRoute {
    ticket: String,
    publisher: EndpointId,
}

impl FromStr for PrivateRoute {
    type Err = anyhow::Error;

    fn from_str(ticket: &str) -> Result<Self> {
        let target = address::connection(ticket).context("Invalid account route")?;
        ensure!(
            target.token.is_none() && !target.addr.addrs.is_empty(),
            "Use an explicit Kade address without an invitation"
        );
        Ok(Self {
            ticket: ticket.to_owned(),
            publisher: target.addr.id,
        })
    }
}

impl PrivateRoute {
    pub(super) fn ticket(&self) -> &str {
        &self.ticket
    }
}

struct Account {
    route: PrivateRoute,
    devices: HashSet<EndpointId>,
}

pub(super) struct AccountPolicy(HashMap<AccountName, Account>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    accounts: Vec<AccountEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountEntry {
    name: String,
    address: String,
    devices: Vec<EndpointId>,
}

impl AccountPolicy {
    pub(super) fn load(path: &Path) -> Result<Self> {
        Self::read(path).with_context(|| format!("Cannot load account policy {}", path.display()))
    }

    fn read(path: &Path) -> Result<Self> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        ensure!(
            file.metadata()?.is_file(),
            "Expected a regular account policy file"
        );
        let mut bytes = Vec::new();
        file.take((MAX_POLICY_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_POLICY_BYTES,
            "Account policy is too large"
        );

        let text = str::from_utf8(&bytes)?.trim_start();
        ensure!(text.starts_with('{'), "Expected an account policy object");
        let PolicyFile { accounts } = serde_json::from_str(text)?;
        let mut hosts = HashSet::new();
        let mut entries = HashMap::new();
        for entry in accounts {
            let name = entry.name.parse()?;
            let route: PrivateRoute = entry.address.parse()?;
            ensure!(
                hosts.insert(route.publisher),
                "Several accounts use the same publisher key"
            );
            let account = Account {
                route,
                devices: entry.devices.into_iter().collect(),
            };
            ensure!(
                entries.insert(name, account).is_none(),
                "Duplicate account name"
            );
        }
        Ok(Self(entries))
    }

    pub(super) fn route(&self, name: &AccountName, device: EndpointId) -> Option<&PrivateRoute> {
        let account = self.0.get(name)?;
        account.devices.contains(&device).then_some(&account.route)
    }
}
