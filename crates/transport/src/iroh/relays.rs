//! Count the routes that need each relay.

use iroh::{Endpoint, EndpointAddr, RelayConfig, RelayUrl};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

#[derive(Default)]
pub(super) struct RelayRoutes {
    clients: Mutex<HashMap<RelayUrl, usize>>,
    installed: AsyncMutex<HashSet<RelayUrl>>,
}

impl RelayRoutes {
    pub(super) fn retain(&self, target: &EndpointAddr) {
        let mut clients = self.clients.lock().expect("Iroh relay leases");
        for relay in target.relay_urls() {
            *clients.entry(relay.clone()).or_default() += 1;
        }
    }

    pub(super) fn release(&self, target: &EndpointAddr) -> Vec<RelayUrl> {
        let mut clients = self.clients.lock().expect("Iroh relay leases");
        target
            .relay_urls()
            .filter_map(|relay| {
                let Entry::Occupied(mut lease) = clients.entry(relay.clone()) else {
                    unreachable!("each client retains its relay routes");
                };

                if *lease.get() > 1 {
                    *lease.get_mut() -= 1;
                    return None;
                }

                Some(lease.remove_entry().0)
            })
            .collect()
    }

    pub(super) async fn install(&self, endpoint: &Endpoint, target: &EndpointAddr) {
        let mut installed = self.installed.lock().await;
        for relay in target.relay_urls() {
            if installed.insert(relay.clone()) {
                let config = Arc::new(RelayConfig::from(relay.clone()));
                endpoint.insert_relay(relay.clone(), config).await;
            }
        }
    }

    pub(super) async fn remove_unused(&self, endpoint: &Endpoint, released: Vec<RelayUrl>) {
        let mut installed = self.installed.lock().await;

        for relay in released {
            let in_use = self
                .clients
                .lock()
                .expect("Iroh relay leases")
                .contains_key(&relay);
            if !in_use && installed.remove(&relay) {
                endpoint.remove_relay(&relay).await;
            }
        }
    }

    pub(super) async fn is_installed(&self, relay: &RelayUrl) -> bool {
        self.installed.lock().await.contains(relay)
    }
}
