//! A host has one catalog connection and one activity feed, independent of its views.

mod activity;
mod connection;
pub mod devices;
mod diagnostics;
mod edits;
mod files;
mod watch;
pub use watch::FileWatch;
mod launch;
pub mod order;
pub mod recovery;
mod run;
mod services;
mod snapshot;
mod startup;
mod subscriptions;

use crate::session::{SessionEngines, SessionScope, SessionSnapshot};
use crate::workspace::accepts_snapshot;
use crate::{Connection, Endpoint, Lease, Link, Result};
pub use activity::{ActivityFeed, HostActivity, Observation, TerminalPresentation};
pub use connection::{ATTACH_TIMEOUT, Host};
pub use diagnostics::{LoggedRequest, RequestOutcome};
use kade_protocol::SessionId;
use kade_protocol::api::activity::{ActivityUpdate, HostNotice};
use kade_protocol::api::catalog::WorkspaceSnapshot;
pub use launch::{PendingLaunch, Registration, WindowLaunch};
pub(crate) use run::ServerRun;
pub use snapshot::HostSnapshot;
use std::sync::Arc;
use std::time::Instant;
pub use subscriptions::SessionFeed;

/// The receiver of this stream owns the connection lease.
pub enum Event {
    /// Start a new connection attempt.
    Opening(Lease),
    /// First complete catalog.
    Bootstrap(Connection, WorkspaceSnapshot),
    /// Subsequent complete catalog.
    Update(Connection, WorkspaceSnapshot),
    /// A report belongs to the catalog connection that requested it.
    Activity(Connection, Result<ActivityUpdate>),
    /// The transport stopped.
    Lost(Connection),
}

/// A change that the views of this host must apply.
pub enum Change {
    /// The catalog watcher started a connection attempt.
    Connecting,
    /// Open the activity stream once for this connection.
    Connected(Connection),
    /// Reconcile the current layout and session list.
    Workspace,
    /// Refresh program status without applying the layout again.
    Activity,
    /// Show this event once, without putting it in the shared snapshot.
    Notice(HostNotice),
    /// Disable edits and clear live program status.
    Disconnected,
}

/// A new window reads the current state without starting another subscription.
#[derive(Clone)]
pub struct Snapshot {
    /// All session and tab state from one revision.
    pub workspace: Arc<HostSnapshot>,
    /// Most recent report from the same connection.
    pub activity: Arc<HostActivity>,
}

/// Serializes catalog and activity changes at the host boundary.
#[derive(Default)]
pub struct ServerEngine {
    link: Link<Snapshot>,
    resume_from: Option<Arc<HostSnapshot>>,
    sessions: SessionEngines,
}

impl ServerEngine {
    /// Start the catalog watcher with this endpoint.
    #[must_use]
    pub fn endpoint(&self) -> Endpoint {
        self.link.endpoint()
    }

    /// Whether the catalog watcher has started an attempt and awaits its first snapshot.
    #[must_use]
    pub const fn connecting(&self) -> bool {
        self.link.connecting()
    }

    /// Return a snapshot only while its connection is current.
    #[must_use]
    pub const fn current(&self) -> Option<&Snapshot> {
        self.link.current()
    }

    /// Read one confirmed session independently of the other sessions.
    #[must_use]
    pub fn session(&self, id: Option<SessionId>) -> Option<Arc<SessionSnapshot>> {
        self.current()?.workspace.session(id).cloned()
    }

    /// Follow only the structure and descriptors of one session. Content is opt-in.
    #[must_use]
    pub fn subscribe(&self, id: Option<SessionId>) -> Option<SessionFeed> {
        self.sessions.subscribe(SessionScope::from(id))
    }

    /// Ignore delayed frames, duplicate bootstraps and callbacks from another host.
    #[must_use]
    pub fn receive(&mut self, event: Event, now: Instant) -> Option<Change> {
        let change = self.accept(event, now)?;
        match &change {
            Change::Connected(connection) => {
                let current = self.link.get_mut(connection)?;
                if let Some(metadata) = self.sessions.install(&current.workspace) {
                    current.activity.publish_metadata(metadata);
                }
            }
            Change::Disconnected => self.sessions.disconnect(),
            Change::Connecting | Change::Workspace | Change::Activity | Change::Notice(_) => {}
        }
        Some(change)
    }

    fn accept(&mut self, event: Event, now: Instant) -> Option<Change> {
        let previous = match event {
            Event::Opening(lease) => self.link.begin(lease)?,
            Event::Lost(connection) => self.link.disconnect(&connection)?,
            Event::Bootstrap(connection, snapshot) => {
                if self.resume_from.as_ref().is_some_and(|old| {
                    !accepts_snapshot(&old.catalog.version, &snapshot.catalog.version, false)
                }) {
                    self.link.disconnect(&connection);
                    return None;
                }
                let state = Snapshot {
                    workspace: HostSnapshot::project_live(
                        snapshot,
                        self.resume_from.as_deref(),
                        &self.sessions,
                    ),
                    activity: Arc::default(),
                };
                if !self.link.bootstrap(&connection, state) {
                    return None;
                }
                self.resume_from = None;
                return Some(Change::Connected(connection));
            }
            Event::Update(connection, snapshot) => {
                let state = self.link.get_mut(&connection)?;
                let old = &state.workspace.catalog.version;
                let next = &snapshot.catalog.version;
                if !accepts_snapshot(old, next, true) {
                    return None;
                }
                state.workspace =
                    HostSnapshot::project_live(snapshot, Some(&state.workspace), &self.sessions);
                state.activity.reconcile(&state.workspace.catalog);
                if let Some(metadata) = self.sessions.install(&state.workspace) {
                    state.activity.publish_metadata(metadata);
                }
                return Some(Change::Workspace);
            }
            Event::Activity(connection, result) => {
                let state = self.link.get_mut(&connection)?;
                state.activity = match result {
                    Ok(ActivityUpdate::Metadata(snapshot)) => {
                        let epoch = state.workspace.catalog.version.epoch;
                        let metadata = self.sessions.update_metadata(epoch, snapshot)?;
                        state.activity.publish_metadata(metadata);
                        return Some(Change::Activity);
                    }
                    Ok(ActivityUpdate::Report(rows)) => {
                        state.activity.report(&state.workspace.catalog, rows, now)
                    }
                    Ok(ActivityUpdate::Notice(event)) => {
                        return (state.workspace.catalog.process(&event.pane)
                            == Some(event.address))
                        .then_some(Change::Notice(event));
                    }
                    Err(_) => {
                        self.sessions.clear_metadata();
                        Arc::new(HostActivity::unavailable())
                    }
                };
                return Some(Change::Activity);
            }
        };
        self.resume_from = Some(previous.workspace);
        Some(Change::Disconnected)
    }
}

impl Drop for ServerEngine {
    fn drop(&mut self) {
        self.sessions.close();
    }
}

#[cfg(test)]
mod tests;
