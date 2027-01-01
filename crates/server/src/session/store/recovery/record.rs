//! Keep the layout readable by hosts that do not restore tunnels.

use super::{SavedTunnel, SavedWorkspace};
use crate::persistence::{self, WorkspaceRecord};
use crate::{Error, Result};
use kade_protocol::api::block::MAX_SERVICES;
use kade_session::SessionId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const LAYOUT_VERSION: u32 = 7;
pub(super) const FILE_LAYOUT_VERSION: u32 = 9;
const INLINE_TUNNELS_VERSION: u32 = 8;
const TUNNELS_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTunnels {
    version: u32,
    owners: BTreeSet<SessionId>,
    tunnels: Vec<SavedTunnel>,
}

fn tunnel_owners(tunnels: &[SavedTunnel]) -> BTreeSet<SessionId> {
    tunnels.iter().filter_map(|entry| entry.session).collect()
}

fn checked_tunnels(text: &str) -> Result<Vec<SavedTunnel>> {
    let records: SavedTunnels = serde_json::from_str(text).map_err(Error::Decode)?;
    if records.version != TUNNELS_VERSION {
        return Err(Error::Saved("Unsupported saved tunnel version"));
    }
    if records.tunnels.len() > MAX_SERVICES {
        return Err(Error::Saved("Too many saved tunnels"));
    }
    if records.owners != tunnel_owners(&records.tunnels) {
        return Err(Error::Saved("Invalid saved tunnel owner"));
    }

    Ok(records.tunnels)
}

impl SavedWorkspace {
    pub(super) fn encode(&self) -> persistence::Result<WorkspaceRecord> {
        let tunnels = self.tunnels.as_ref().filter(|list| !list.is_empty());
        let tunnels = tunnels
            .map(|list| {
                serde_json::to_string(&SavedTunnels {
                    version: TUNNELS_VERSION,
                    owners: tunnel_owners(list),
                    tunnels: list.clone(),
                })
            })
            .transpose()?;
        Ok(WorkspaceRecord {
            layout: serde_json::to_string(self)?,
            tunnels,
        })
    }

    pub(super) fn decode(record: WorkspaceRecord) -> Result<Self> {
        let mut saved: Self = serde_json::from_str(&record.layout).map_err(Error::Decode)?;
        if saved.version == FILE_LAYOUT_VERSION {
            saved.version = LAYOUT_VERSION;
        } else if !saved.file_windows.is_empty() {
            return Err(Error::Version(saved.version));
        }
        match (saved.version, &saved.tunnels, record.tunnels) {
            (LAYOUT_VERSION, None, None) => {}
            (LAYOUT_VERSION, None, Some(text)) => {
                let mut tunnels = checked_tunnels(&text)?;
                tunnels.retain(|entry| saved.accepts_tunnel_owner(entry.session));
                saved.tunnels = Some(tunnels);
            }
            (INLINE_TUNNELS_VERSION, Some(_), None) => saved.version = LAYOUT_VERSION,
            (LAYOUT_VERSION | INLINE_TUNNELS_VERSION, _, _) => {
                return Err(Error::Saved("Invalid saved tunnel list"));
            }
            (version, _, _) => return Err(Error::Version(version)),
        }
        Ok(saved)
    }
}
