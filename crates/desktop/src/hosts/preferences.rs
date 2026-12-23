//! Private sidebar order and workspace windows on this device.

use super::WindowSpec;
use crate::connection::{self, Host};
use crate::resume::ViewPreferences;
use crate::window::Placement;
use anyhow::{Result, ensure};
use kade_client::connection::hosts::{self, SavedHost};
use kade_client::connection::{Access, ClientPool, PeerId};
use kade_protocol::WindowId;
use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

const OPEN_HOSTS_FILE: &str = "open-hosts.json";
const SIDEBAR_ORDER_FILE: &str = "sidebar-order.json";
const MAX_PREFERENCE_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_WINDOWS: usize = 16;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WindowSet<T> {
    Open(Vec<T>),
    Closed(T),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(into = "String")]
enum HostId {
    Local,
    Remote(PeerId),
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

pub(crate) struct Launch {
    pub(crate) windows: Vec<WindowSpec>,
    pub(crate) directory: Option<PathBuf>,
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
