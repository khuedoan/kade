//! Private sidebar order and workspace windows on this device.

use super::WindowSpec;
use crate::connection::{self, Host};
use crate::resume::ViewPreferences;
use crate::window::Placement;
use anyhow::{Result, ensure};
use kade_client::connection::hosts::{self, SavedHost};
use kade_client::connection::{Access, ClientPool, PeerId};
use kade_config::Workspace;
use kade_protocol::WindowId;
use kade_protocol::shared::MAX_HOSTS;
use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

const OPEN_HOSTS_FILE: &str = "open-hosts.json";
const SIDEBAR_ORDER_FILE: &str = "sidebar-order.json";
const MAX_PREFERENCE_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_WINDOWS: usize = 16;

pub(super) fn sidebar_order() -> Result<Vec<String>> {
    let Some(data) = read(SIDEBAR_ORDER_FILE)? else {
        return Ok(Vec::new());
    };
    Ok(serde_json::from_slice(&data)?)
}

fn read(name: &str) -> Result<Option<Vec<u8>>> {
    Ok(kade_paths::read_private(
        &kade_paths::hosts()?.join(name),
        MAX_PREFERENCE_BYTES,
    )?)
}

pub(super) fn save_sidebar_order(order: &[String]) -> Result<()> {
    let ids: Vec<_> = order.iter().filter_map(|key| HostId::parse(key)).collect();
    save(&kade_paths::hosts()?, SIDEBAR_ORDER_FILE, &ids)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WindowSet<T> {
    Open(Vec<T>),
    Closed(T),
}

pub(super) fn save_windows(dir: &Path, windows: &WindowSet<SavedWindow>) -> Result<()> {
    save(dir, OPEN_HOSTS_FILE, windows)
}

fn save(dir: &Path, name: &str, value: &(impl Serialize + ?Sized)) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(
        data.len() as u64 <= MAX_PREFERENCE_BYTES,
        "The desktop preferences are too large"
    );

    kade_paths::private_directory(dir)?;
    let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
    kade_paths::replace_private(&dir.join(name), |file| file.write_all(&data))?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(into = "String")]
enum HostId {
    Local,
    Remote(PeerId),
}

impl HostId {
    fn from_host(host: &Host) -> Option<Self> {
        if host.is_this_computer() {
            (!cfg!(any(target_os = "ios", target_os = "android"))).then_some(Self::Local)
        } else {
            Some(Self::Remote(host.remote_client()?.target_id().clone()))
        }
    }

    fn parse(id: &str) -> Option<Self> {
        if id == "local" {
            return Some(Self::Local);
        }
        let key = id.strip_prefix("iroh:")?;
        let peer = key.parse::<PeerId>().ok()?;
        (peer.as_str() == key).then_some(Self::Remote(peer))
    }
}

impl From<HostId> for String {
    fn from(id: HostId) -> Self {
        match id {
            HostId::Local => "local".into(),
            HostId::Remote(peer) => format!("iroh:{peer}"),
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(super) struct SavedWindow {
    hosts: Vec<HostId>,
    placement: Option<Placement>,
    tab: Option<WindowId>,
    sidebar_width: Option<i32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    views: BTreeMap<String, ViewPreferences>,
}

impl SavedWindow {
    pub(super) fn capture(window: &WindowSpec) -> Option<Self> {
        let mut views = BTreeMap::new();
        let hosts: Vec<_> = window
            .machines
            .iter()
            .filter_map(|(host, _)| {
                let id = HostId::from_host(host)?;
                if let Some(prefs) = window.views.get(host.identity()) {
                    views.insert(String::from(id.clone()), prefs.clone());
                }
                Some(id)
            })
            .take(MAX_HOSTS)
            .collect();
        let active = HostId::from_host(&window.machines.first()?.0);
        let tab = active.and(window.tab);
        (!hosts.is_empty()).then_some(Self {
            hosts,
            placement: window.placement,
            tab,
            sidebar_width: window.sidebar_width,
            views,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Record {
    hosts: Vec<String>,
    #[serde(default, deserialize_with = "optional")]
    placement: Option<Placement>,
    #[serde(default, deserialize_with = "optional")]
    tab: Option<WindowId>,
    #[serde(default, deserialize_with = "optional")]
    sidebar_width: Option<i32>,
    #[serde(default, deserialize_with = "optional")]
    views: Option<BTreeMap<String, ViewPreferences>>,
}

fn optional<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Field<T> {
        Valid(T),
        Invalid(IgnoredAny),
    }
    Ok(match Field::deserialize(input)? {
        Field::Valid(value) => Some(value),
        Field::Invalid(_) => None,
    })
}

fn decode(bytes: &[u8]) -> Result<Vec<SavedWindow>> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Entry(#[serde(deserialize_with = "optional")] Option<Record>);

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum File {
        Windows(WindowSet<Entry>),
        Machines(Vec<String>),
    }
    let records = match serde_json::from_slice(bytes)? {
        File::Windows(WindowSet::Open(windows)) => windows,
        File::Windows(WindowSet::Closed(window)) => vec![window],
        File::Machines(hosts) => vec![Entry(Some(Record {
            hosts,
            ..Record::default()
        }))],
    };

    let mut remaining = MAX_HOSTS;
    let mut windows = Vec::new();
    for record in records
        .into_iter()
        .take(MAX_WINDOWS)
        .filter_map(|entry| entry.0)
    {
        let mut seen = HashSet::new();
        let mut hosts = Vec::new();
        let mut tab = record.tab;
        for (index, value) in record.hosts.iter().take(remaining).enumerate() {
            if let Some(id) = HostId::parse(value)
                && seen.insert(id.clone())
            {
                if hosts.is_empty() && index != 0 {
                    tab = None;
                }
                hosts.push(id);
            }
        }
        if !hosts.is_empty() {
            remaining -= hosts.len();
            windows.push(SavedWindow {
                hosts,
                placement: record.placement,
                tab,
                views: record.views.unwrap_or_default(),
                sidebar_width: record.sidebar_width.filter(|width| {
                    (Workspace::MIN_SIDEBAR_WIDTH..=Workspace::MAX_SIDEBAR_WIDTH).contains(width)
                }),
            });
        }
    }
    Ok(windows)
}

fn reopen(
    windows: Vec<SavedWindow>,
    saved: &[SavedHost],
    local: impl Fn() -> Result<Host>,
    connect: impl Fn(&SavedHost) -> kade_client::Result<Host>,
) -> Vec<WindowSpec> {
    let mut opened = HashMap::new();
    let mut restored = Vec::new();
    for mut window in windows {
        let mut request = WindowSpec::new(Vec::new());
        request.placement = window.placement;
        request.sidebar_width = window.sidebar_width;
        for (index, id) in window.hosts.into_iter().enumerate() {
            let view = window.views.remove(&String::from(id.clone()));
            let machine = opened.entry(id).or_insert_with_key(|id| match id {
                HostId::Local => local().ok().map(|host| (host, None)),
                HostId::Remote(peer) => {
                    let entry = saved.iter().find(|entry| entry.key.id() == peer)?;
                    connect(entry)
                        .inspect_err(|_| tracing::warn!("Cannot reopen machine"))
                        .ok()
                        .map(|host| (host, Some(entry.label.clone())))
                }
            });
            if let Some(machine) = machine {
                if index == 0 {
                    request.tab = window.tab;
                }
                if let Some(view) = view {
                    request.views.insert(machine.0.identity().to_owned(), view);
                }
                request.machines.push(machine.clone());
            }
        }
        if !request.machines.is_empty() {
            restored.push(request);
        }
    }
    restored
}

pub(crate) struct Launch {
    pub(crate) windows: Vec<WindowSpec>,
    pub(crate) directory: Option<PathBuf>,
}

pub(crate) fn initial_windows(
    hosts: Vec<Host>,
    clients: &ClientPool,
    access: &Access,
) -> Result<Launch> {
    if !hosts.is_empty() {
        return Ok(Launch {
            windows: vec![WindowSpec::new(
                hosts.into_iter().map(|host| (host, None)).collect(),
            )],
            directory: None,
        });
    }

    let windows = read(OPEN_HOSTS_FILE)
        .and_then(|bytes| bytes.as_deref().map_or_else(|| Ok(Vec::new()), decode))
        .unwrap_or_else(|_| {
            tracing::warn!("Cannot restore open windows");
            Vec::new()
        });
    let saved = if access.remote()
        && windows
            .iter()
            .flat_map(|w| &w.hosts)
            .any(|id| matches!(id, HostId::Remote(_)))
    {
        hosts::list()
            .unwrap_or_else(|_| {
                tracing::warn!("Cannot read saved machines");
                Vec::new()
            })
            .into_iter()
            .filter(|host| access.saved(host))
            .collect()
    } else {
        Vec::new()
    };
    let mut requests = reopen(windows, &saved, connection::this_computer, |entry| {
        clients.reopen(entry)
    });
    if requests.is_empty() {
        requests.push(WindowSpec::new(vec![(connection::this_computer()?, None)]));
    }
    Ok(Launch {
        windows: requests,
        directory: kade_paths::hosts().ok(),
    })
}

#[cfg(test)]
pub(crate) fn test_host(index: u8, label: &str) -> SavedHost {
    const IDS: [&str; 4] = [
        "14361b133182ce7aa97ddf22370a7fe436446e30323f3ec0c7a2ea4cd95c58da",
        "2946aede2f9a8e5fe8ef9c30773cf7a779d5e59b8c7ab845e19ac2d843cc3c7c",
        "046cd15dbb627b17f52739049f1c42f02f43535b7280435c7fce916529f408db",
        "6237689e31bea0485b2381613e17154dca0bb9160a8e168fee2b8e87a3daccbb",
    ];
    SavedHost::try_new(IDS[usize::from(index)].to_owned(), label.to_owned()).unwrap()
}

#[cfg(test)]
mod tests;
