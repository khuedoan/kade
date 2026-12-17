//! A single application event loop can follow multiple independent servers.

pub mod checkpoint;

use crate::Error;
use crate::host::recovery::RetryDelay;
use crate::host::{Change, Event, Host, ServerEngine, SessionFeed, Snapshot};
use async_channel::{Receiver, Sender};
use kade_protocol::SessionId;
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Instant;

/// One catalog and activity subscription per open host.
pub struct Hub {
    servers: HashMap<Arc<str>, Server>,
    sender: Sender<Delivery>,
}

struct Server {
    host: Host,
    engine: ServerEngine,
    active: Arc<()>,
    retry: Arc<RetryDelay>,
}

/// The receiving half is separate so a UI can change subscriptions while waiting.
pub struct Inbox(Receiver<Delivery>);

/// Hand this message to the same hub to check both server and connection identity.
pub struct Delivery {
    identity: Arc<str>,
    event: Event,
    failure: Option<Error>,
}

/// A change for the views of one host.
pub struct Update {
    /// Stable host key for routing this event to its views.
    pub identity: Arc<str>,
    /// Effect of the event on the server.
    pub change: Change,
    /// Latest connected state, absent after disconnect.
    pub current: Option<Snapshot>,
    /// Reason the catalog stopped, if this update ends its connection.
    pub failure: Option<Error>,
}

struct Worker {
    identity: Arc<str>,
    active: Weak<()>,
    sender: Sender<Delivery>,
}

impl Worker {
    fn stopped(&self) -> bool {
        self.active.strong_count() == 0 || self.sender.is_closed()
    }

    fn send(&self, event: Event, failure: Option<Error>) -> bool {
        !self.stopped()
            && self
                .sender
                .send_blocking(Delivery {
                    identity: Arc::clone(&self.identity),
                    event,
                    failure,
                })
                .is_ok()
    }
}

impl Hub {
    /// Create an empty hub and its sole receiver.
    #[must_use]
    pub fn new() -> (Self, Inbox) {
        let (sender, receiver) = async_channel::bounded(48);
        (
            Self {
                servers: HashMap::new(),
                sender,
            },
            Inbox(receiver),
        )
    }

    /// Join an open server or start its subscription. Use the returned host for
    /// requests so all views share the same client identity and Undo reservations.
    pub fn connect(&mut self, host: Host) -> Host {
        if let Some(existing) = self.servers.get(host.identity()) {
            return existing.host.clone();
        }
        let identity: Arc<str> = host.identity().into();
        let engine = ServerEngine::default();
        let endpoint = engine.endpoint();
        let active = Arc::new(());
        let retry = Arc::new(RetryDelay::default());
        let worker = Worker {
            identity: Arc::clone(&identity),
            active: Arc::downgrade(&active),
            sender: self.sender.clone(),
        };
        let connection = host.clone();
        let delay = Arc::clone(&retry);
        thread::spawn(move || {
            connection.watch_catalog_with_errors(
                &endpoint,
                &delay,
                || worker.stopped(),
                |event, failure| worker.send(event, failure),
            );
        });
        self.servers.insert(
            identity,
            Server {
                host: host.clone(),
                engine,
                active,
                retry,
            },
        );
        host
    }

    /// Stop both workers and invalidate their pending callbacks.
    pub fn disconnect(&mut self, identity: &str) {
        if let Some(Server { active, retry, .. }) = self.servers.remove(identity) {
            drop(active);
            retry.cancel();
        }
    }

    /// Read the server state without starting another catalog subscription.
    #[must_use]
    pub fn server(&self, identity: &str) -> Option<&ServerEngine> {
        Some(&self.servers.get(identity)?.engine)
    }

    /// Follow one session on a connected server without opening any terminal streams.
    #[must_use]
    pub fn subscribe(&self, identity: &str, session: Option<SessionId>) -> Option<SessionFeed> {
        self.servers.get(identity)?.engine.subscribe(session)
    }

    /// Apply an event only if it belongs to the active server connection.
    #[must_use]
    pub fn receive(&mut self, delivery: Delivery) -> Option<Update> {
        let Delivery {
            identity,
            event,
            failure,
        } = delivery;
        let server = self.servers.get_mut(&identity)?;
        let opening = matches!(&event, Event::Opening(lease)
            if server.engine.endpoint().accepts(&lease.connection()));
        let connecting_failed = matches!(&event, Event::Lost(connection)
            if server.engine.connecting() && server.engine.endpoint().accepts(connection));
        let change = server
            .engine
            .receive(event, Instant::now())
            .or_else(|| opening.then_some(Change::Connecting))
            .or_else(|| connecting_failed.then_some(Change::Disconnected))?;
        if let Change::Connected(connection) = &change {
            if let Some(snapshot) = server.engine.current() {
                let _previous = snapshot.workspace.run.client.set(server.host.client_id());
            }
            let connection = connection.clone();
            let endpoint = server.engine.endpoint();
            let host = server.host.clone();
            let worker = Worker {
                identity: Arc::clone(&identity),
                active: Arc::downgrade(&server.active),
                sender: self.sender.clone(),
            };
            thread::spawn(move || {
                host.watch_activity(
                    &endpoint,
                    &connection,
                    || worker.stopped(),
                    |event| worker.send(event, None),
                );
            });
        }
        Some(Update {
            identity,
            change,
            current: server.engine.current().cloned(),
            failure,
        })
    }
}

impl Inbox {
    /// Wait for any host without borrowing the hub.
    pub async fn next(&self) -> Option<Delivery> {
        self.0.recv().await.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    #[tokio::test]
    async fn disconnect_releases_a_failed_catalog_subscription() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let (mut hub, inbox) = Hub::new();
        let host = hub.connect(Host::directory(root.path())?);
        let next = || timeout(Duration::from_secs(5), inbox.next());
        let opening = hub.receive(next().await?.unwrap()).unwrap();
        assert!(matches!(opening.change, Change::Connecting));
        let lost = hub.receive(next().await?.unwrap()).unwrap();
        assert!(matches!(lost.change, Change::Disconnected));
        assert!(matches!(lost.failure, Some(Error::Socket(..))));

        hub.disconnect(host.identity());
        drop(hub);
        assert!(
            timeout(Duration::from_millis(500), inbox.next())
                .await?
                .is_none()
        );
        Ok(())
    }
}
