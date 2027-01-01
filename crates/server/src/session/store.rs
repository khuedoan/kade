//! Serialize writes while readers keep the last published workspace.

mod edit;
mod files;
mod recovery;
mod starts;
mod waiters;

use super::launch::{LaunchClaim, RunReceipt};
use super::receipts::Receipts;
use super::service::ServiceReceipt;
use super::{HostSettings, MovePane, Sessions, SwapPanes, Workspace};
use crate::activity::ActivityChange;
use crate::admission::{Admission, Caller};
use crate::blocks::terminal::TerminalProcess;
use crate::blocks::{Endpoint, ExternalReply};
use crate::events::{Events, PaneChange, WorkspaceEvent};
use crate::persistence::Store;
use crate::persistence::checkpoints::DirectoryCheckpoints;
use crate::programs::RestartRules;
use crate::{Error, Result};
pub(super) use edit::Edit;
use kade_config::Config;
use kade_protocol::api::catalog::{CatalogVersion, PlacementReceipt};
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowBuildReceipt;
use kade_protocol::{BlockId, BootId, ProcessRef, RequestId, SessionId};
use kade_session::Presence;
use recovery::SaveReason;
use starts::Starts;
pub(super) use starts::{Claim, Start, StartReceipt};
use std::mem;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::time::Duration;
use waiters::CloseWaiter;

pub(super) struct SessionStore {
    writer: Mutex<WriterState>,
    published: Mutex<Published>,
    changed: Condvar,
}

#[derive(Default)]
pub(super) struct WriterState {
    placements: Starts<PlacementReceipt>,
    moves: Receipts<PlacementReceipt, RequestId>,
    swaps: Receipts<CatalogVersion, RequestId>,
    runs: Starts<RunReceipt>,
    creations: Starts<SessionCreateReceipt>,
    builds: Starts<WindowBuildReceipt>,
    services: Starts<ServiceReceipt>,
}

impl WriterState {
    pub(super) fn launches(&self) -> impl Iterator<Item = &LaunchClaim> {
        self.placements
            .claims()
            .chain(self.runs.claims())
            .chain(self.creations.claims().flatten())
            .chain(self.builds.claims().flatten())
    }

    pub(super) fn creating(&self) -> usize {
        self.creations.claims().len()
    }

    pub(super) fn owns(&self, session: SessionId) -> bool {
        self.creations.reserves_session(session)
            || self.launches().any(|claim| claim.owner == Some(session))
            || self.services.claims().any(|owner| *owner == Some(session))
    }
}

struct Published {
    current: Arc<Workspace>,
    close_waiters: Vec<CloseWaiter>,
}

#[derive(Clone, Copy)]
pub(crate) enum StopCondition {
    Confirmed,
    Idle,
    IdleForUpdate,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Unchanged,
    Internal,
    Live,
    Checkpoint,
    Durable,
}

pub(super) struct Committed<T> {
    pub(super) value: T,
    pub(super) version: CatalogVersion,
}

impl Sessions {
    #[cfg(test)]
    pub(super) fn for_test(root: &Path, config: Config, store: Option<Store>) -> Arc<Self> {
        use crate::Server;
        use crate::blocks::ProviderRegistry;

        Server::new(
            root.join("host"),
            config,
            store,
            ProviderRegistry::default(),
            Arc::default(),
        )
        .sessions
    }

    pub(crate) fn new(
        epoch: BootId,
        socket: PathBuf,
        config: Config,
        store: Option<Store>,
        stopping: Arc<AtomicBool>,
        events: Arc<Events>,
        activity_change: Arc<ActivityChange>,
    ) -> Self {
        let rules = if store.is_some() {
            RestartRules::load().unwrap_or_else(|error| {
                tracing::warn!(reason = error.as_ref(), "Cannot load restart rules");
                RestartRules::default()
            })
        } else {
            RestartRules::default()
        };

        let settings = Arc::new(HostSettings::from(config));
        Self {
            storage: SessionStore {
                writer: Mutex::default(),
                published: Mutex::new(Published {
                    current: Arc::new(Workspace::new(epoch, settings)),
                    close_waiters: Vec::new(),
                }),
                changed: Condvar::new(),
            },
            events,
            activity_change,
            epoch,
            directories: DirectoryCheckpoints::default(),
            store,
            rules,
            login_environment: Arc::default(),
            socket,
            stopping,
        }
    }

    fn published(&self) -> MutexGuard<'_, Published> {
        self.storage.published.lock().expect("published workspace")
    }

    fn writer(&self) -> MutexGuard<'_, WriterState> {
        self.storage.writer.lock().expect("session writer")
    }

    fn try_writer(&self) -> Option<MutexGuard<'_, WriterState>> {
        match self.storage.writer.try_lock() {
            Ok(writer) => Some(writer),
            Err(TryLockError::WouldBlock) => None,
            Err(TryLockError::Poisoned(error)) => panic!("workspace writer: {error}"),
        }
    }

    pub(crate) fn read(&self) -> Arc<Workspace> {
        Arc::clone(&self.published().current)
    }

    pub(crate) fn try_reload(&self, config: Config) -> Result<bool> {
        let settings = HostSettings::from(config);
        let Some(writer) = self.try_writer() else {
            return Ok(false);
        };
        self.check_running()?;
        let mut edit = Edit::new(self.read());
        let current = edit.state().settings.as_ref();
        if *current == settings {
            self.login_environment.invalidate();
            return Ok(true);
        }
        if writer.creating() != 0 || writer.launches().next().is_some() {
            return Ok(false);
        }

        let change = if current.split_policy != settings.split_policy
            || current.undo_seconds != settings.undo_seconds
        {
            Change::Live
        } else {
            Change::Internal
        };
        edit.stage(change).settings = Arc::new(settings);
        let applied = self.commit(edit, (), |commit| commit)?;
        self.login_environment.invalidate();
        drop(writer);
        applied.finish();
        Ok(true)
    }

    pub(super) fn publish_provider_events(
        &self,
        access: &Admission,
        block: BlockId,
        endpoint: &Arc<Endpoint>,
        reply: ExternalReply,
    ) {
        let writer = self.writer();
        let state = self.read();
        let Ok(service) = state.service(access, block) else {
            return;
        };
        if !Arc::ptr_eq(endpoint, service.value.endpoint()) {
            return;
        }

        self.events.provider(block, service.scope.id(), reply);
        drop(writer);
    }

    pub(crate) const fn persistent(&self) -> bool {
        self.store.is_some()
    }

    fn check_running(&self) -> Result<()> {
        if self.stopping.load(Ordering::Relaxed) {
            return Err(Error::Stopping);
        }
        Ok(())
    }

    pub(super) fn transact<T>(
        &self,
        change: impl FnOnce(&mut Edit, &WriterState) -> Result<T>,
    ) -> Result<Committed<T>> {
        let writer = self.writer();
        self.check_running()?;
        let mut edit = Edit::new(self.read());
        let value = change(&mut edit, &writer)?;
        let result = self.commit(edit, value, |commit| commit);
        drop(writer);
        result.map(Applied::finish)
    }

    pub(crate) fn move_pane(
        &self,
        caller: Caller,
        request_id: RequestId,
        movement: MovePane,
    ) -> Result<PlacementReceipt> {
        let mut writer = self.writer();
        self.check_running()?;
        let attempt = writer.moves.attempt(caller, request_id, &movement)?;
        if let Some(receipt) = writer.moves.lookup(&attempt)? {
            return Ok(receipt);
        }

        let mut edit = Edit::new(self.read());
        let (destination, terminal) = movement.apply(&mut edit, &writer)?;
        let applied = self.commit(edit, (), |commit| {
            let receipt = PlacementReceipt {
                destination,
                terminal,
                version: commit.version,
            };
            writer.moves.commit(attempt, &receipt);
            receipt
        })?;
        drop(writer);
        Ok(applied.finish())
    }

    pub(crate) fn swap_panes(
        &self,
        caller: Caller,
        request_id: RequestId,
        swap: SwapPanes,
    ) -> Result<CatalogVersion> {
        let mut writer = self.writer();
        self.check_running()?;
        let attempt = writer.swaps.attempt(caller, request_id, &swap)?;
        if let Some(version) = writer.swaps.lookup(&attempt)? {
            return Ok(version);
        }

        let mut edit = Edit::new(self.read());
        swap.apply(&mut edit, &writer)?;
        let applied = self.commit(edit, (), |commit| {
            writer.swaps.commit(attempt, &commit.version);
            commit.version
        })?;
        drop(writer);
        Ok(applied.finish())
    }

    pub(super) fn exited(&self, address: ProcessRef) {
        let writer = self.writer();
        let mut edit = Edit::new(self.read());
        let session = edit.state().pane_session(address);
        let Some(exited) = edit.state_mut().process_exited(address) else {
            return;
        };
        if exited.presence == Presence::Listed {
            edit.state_mut().directory.members_changed(session);
            edit.announce(WorkspaceEvent::Pane {
                binding: exited.binding,
                session,
                change: PaneChange::Closed,
            });
        }
        if exited.interactive && exited.presence != Presence::Listed {
            self.clear_resume(address.block);
        }
        let change = if exited.interactive || exited.was_placed {
            Change::Checkpoint
        } else {
            Change::Live
        };
        edit.stage(change);
        let applied = self
            .commit(edit, (), |commit| commit)
            .expect("a process exit always publishes");
        drop(writer);
        applied.finish();
    }

    fn commit<T, V>(
        &self,
        mut edit: Edit,
        value: T,
        record: impl FnOnce(Committed<T>) -> V,
    ) -> Result<Applied<V>> {
        let change = edit.change();
        let notify_subscribers = match change {
            Change::Unchanged => {
                return Ok(Applied {
                    value: record(Committed {
                        value,
                        version: edit.state().version,
                    }),
                    expire: Vec::new(),
                    previous: None,
                });
            }
            Change::Internal => false,
            Change::Live | Change::Checkpoint | Change::Durable => {
                edit.state_mut().reconcile_files()?;
                edit.validate()?;
                let draft = edit.state_mut();
                draft.directory.record_changes(draft.version.revision);
                if change == Change::Durable {
                    self.check_running()?;
                    self.persist(edit.state(), SaveReason::Checkpoint)?;
                } else if change == Change::Checkpoint {
                    self.checkpoint(edit.state());
                }
                true
            }
        };

        if let Some(close) = edit.close.take() {
            close.commit(edit.state_mut());
        }

        let value = record(Committed {
            value,
            version: edit.draft.version,
        });
        let previous = self.publish(edit.draft, edit.visibility);
        if notify_subscribers {
            for event in edit.events {
                self.events.workspace(event);
            }
            self.activity_change.notify();
        }
        Ok(Applied {
            value,
            expire: edit.expire,
            previous: Some(previous),
        })
    }

    fn publish(
        &self,
        draft: Arc<Workspace>,
        visibility: Vec<(Arc<TerminalProcess>, Presence)>,
    ) -> Arc<Workspace> {
        for (terminal, presence) in visibility {
            terminal.set_hidden(presence != Presence::Listed);
        }
        let mut published = self.published();
        let previous = mem::replace(&mut published.current, draft);
        published.complete_close_waiters();
        drop(published);
        self.storage.changed.notify_all();
        previous
    }

    pub(super) fn next_revision(&self, previous: Option<u64>) -> Option<Arc<Workspace>> {
        let pending = |published: &mut Published| {
            previous == Some(published.current.version.revision) && self.check_running().is_ok()
        };
        let (published, _) = self
            .storage
            .changed
            .wait_timeout_while(self.published(), Duration::from_secs(10), pending)
            .expect("wait for a catalog revision");

        (previous != Some(published.current.version.revision) && self.check_running().is_ok())
            .then(|| Arc::clone(&published.current))
    }
}

#[must_use = "finish the edit to release the previous workspace and expire retired terminals"]
struct Applied<V> {
    value: V,
    expire: Vec<Arc<TerminalProcess>>,
    previous: Option<Arc<Workspace>>,
}

impl<V> Applied<V> {
    fn finish(self) -> V {
        drop(self.previous);
        for terminal in self.expire {
            terminal.expire();
        }
        self.value
    }
}
