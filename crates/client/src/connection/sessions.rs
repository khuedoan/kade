//! Report each saved host's sessions as soon as its catalog arrives.

use super::hosts::{self, SavedHost};
use super::{ClientPool, PeerId};
use crate::Result;
use crate::block::Priority;
use crate::host::Host;
use crate::host::recovery::Recovery;
use async_channel::Sender;
use kade_protocol::api::session::SessionView;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::thread;

/// A session found on a saved host that is not open on this client.
pub struct RemoteSession {
    /// Address book entry to use when opening the result.
    pub host: Arc<SavedHost>,
    /// The session in the host catalog.
    pub session: SessionView,
    /// The host name, with a key prefix for duplicate names.
    pub label: Arc<str>,
}

impl ClientPool {
    /// Search saved hosts that are absent from the set of open public keys.
    /// Send each host's matches as soon as its catalog arrives. Drop the
    /// receiver to cancel all probes. An offline host contributes no matches.
    ///
    /// # Errors
    /// Fails if the host directory cannot be read or a worker cannot start.
    ///
    /// # Panics
    /// Panics if a catalog worker panics.
    pub fn search_sessions(
        &self,
        opened: &HashSet<PeerId>,
        mut labels: HashSet<String>,
        updates: &Sender<Vec<RemoteSession>>,
    ) -> Result<()> {
        let mut hosts = hosts::list()?;
        hosts.retain(|host| !opened.contains(host.key.id()));

        let mut repeated = HashSet::new();
        for host in &hosts {
            if !labels.insert(host.label.clone()) {
                repeated.insert(host.label.clone());
            }
        }

        let workers = hosts.len().min(8);
        let pending = Mutex::new(hosts.into_iter());
        thread::scope(|scope| {
            for _ in 0..workers {
                thread::Builder::new().spawn_scoped(scope, || {
                    while !updates.is_closed() {
                        let Some(host) = pending.lock().expect("saved host queue").next() else {
                            break;
                        };

                        let needs_id = repeated.contains(&host.label);
                        if let Ok(sessions) = probe(self, host, needs_id, updates)
                            && !sessions.is_empty()
                            && updates.send_blocking(sessions).is_err()
                        {
                            break;
                        }
                    }
                })?;
            }
            Ok(())
        })
    }
}

fn probe(
    pool: &ClientPool,
    host: SavedHost,
    needs_id: bool,
    updates: &Sender<Vec<RemoteSession>>,
) -> Result<Vec<RemoteSession>> {
    let client = pool.client(host.address())?;
    let recovery = Recovery::new(Host::remote_identity(&client));
    let Some(result) = recovery.probe(
        Priority::Scheduled,
        || !updates.is_closed(),
        || client.workspace_snapshot(updates.closed()),
    ) else {
        return Ok(Vec::new());
    };
    let snapshot = result?;

    let label = if needs_id {
        Arc::from(format!("{:.8} · {}", host.key.id(), host.label))
    } else {
        Arc::from(host.label.as_str())
    };
    let host = Arc::new(host);

    Ok(snapshot
        .catalog
        .sessions
        .into_iter()
        .map(|session| RemoteSession {
            host: Arc::clone(&host),
            label: Arc::clone(&label),
            session,
        })
        .collect())
}
