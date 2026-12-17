//! Project one host into a view. The catalog feed and command replies arrive independently.

mod catalog;
pub mod close;
mod content;
mod display;
mod edits;
mod labels;
mod movement;
mod undo;
mod view;
pub mod work;

use crate::Result;
use crate::host::order::Order;
use crate::host::{HostSnapshot, ServerRun};
use crate::session::structure::{
    Change, Completion, EditReceipt, Reply, Resolution, StructureRequest, StructureTracker,
};
use crate::session::{SessionEdit, Viewport};
use catalog::Assignment;
pub use catalog::{CatalogEdit, SessionSave, TabPosition};
pub use close::Restored;
pub use display::{directory_detail, distinguish_titles};
use edits::ViewEdits;
pub use edits::{AdmittedEdit, AdmittedLaunch};
use kade_protocol::api::catalog::{Catalog, CatalogVersion, WorkspaceSnapshot};
use kade_protocol::api::window::WindowView;
use kade_protocol::{ProcessRef, SessionId, WindowId};
pub use labels::LabelChanges;
use labels::Labels;
use movement::Movement;
pub use movement::{MoveRequest, MoveTarget, MovedPane};
use std::borrow::Cow;
use std::collections::HashSet;
use std::mem;
use std::sync::Arc;
use std::time::Instant;
pub(crate) use undo::History;
pub use undo::{Closed, UndoOffer};
pub use view::{BlockChange, BlockView, SessionChange};

pub(crate) fn accepts_snapshot(
    current: &CatalogVersion,
    next: &CatalogVersion,
    live: bool,
) -> bool {
    !current.observes(next) || (!live && current == next)
}

#[derive(Default)]
enum Subscription {
    #[default]
    Empty,
    Cached(Arc<HostSnapshot>),
    Live(Arc<HostSnapshot>),
}

impl Subscription {
    fn live(&self) -> Option<&Catalog> {
        match self {
            Self::Live(workspace) => Some(&workspace.catalog),
            Self::Empty | Self::Cached(_) => None,
        }
    }

    fn workspace(&self) -> Option<&HostSnapshot> {
        match self {
            Self::Empty => None,
            Self::Cached(workspace) | Self::Live(workspace) => Some(workspace),
        }
    }
}

/// The last complete host revision and any changes admitted by this view.
#[derive(Default)]
pub struct Workspace {
    work_lifetime: Arc<()>,
    labels: Labels,
    subscription: Subscription,
    exited: HashSet<ProcessRef>,
    edits: ViewEdits,
    viewport: Viewport,
    movement: Movement,
    assignment: Option<Assignment>,
    pending_session: Option<SessionEdit>,
    run: Option<Arc<ServerRun>>,
    restored: Option<Restored>,
}

impl Workspace {
    /// Follow the session the user is viewing. A different session can change in the background.
    #[must_use]
    pub fn selected_window(
        &self,
        current: WindowId,
        scope: Option<SessionId>,
        previous: Option<SessionId>,
    ) -> Option<&WindowView> {
        if self.opening(current) || self.edits.writes.pending(current) {
            return None;
        }
        let workspace = self.workspace()?;
        let session = scope.or_else(|| self.tab(current).map_or(previous, |w| w.session));
        workspace
            .session(session)
            .and_then(|engine| engine.active_window())
            .and_then(|id| workspace.tab(id))
            .or_else(|| {
                if scope.is_some() {
                    return None;
                }
                workspace.tabs().iter().find(|w| w.focus.is_active)
            })
    }

    /// Show the last verified structure without authorizing writes or viewer requests.
    #[must_use]
    pub fn from_cache(snapshot: Arc<WorkspaceSnapshot>) -> Self {
        Self {
            subscription: Subscription::Cached(Arc::new(snapshot.into())),
            ..Self::default()
        }
    }

    /// The most recent snapshot, including the last one seen before disconnect.
    #[must_use]
    pub fn workspace(&self) -> Option<&HostSnapshot> {
        self.subscription.workspace()
    }

    /// Whether the host can admit changes.
    #[must_use]
    pub const fn connected(&self) -> bool {
        matches!(self.subscription, Subscription::Live(_))
    }

    /// Commands can only use the catalog of a connected host.
    #[must_use]
    pub fn live(&self) -> Option<&Catalog> {
        self.subscription.live()
    }

    /// The last confirmed tab, including a tab cached while offline.
    #[must_use]
    pub fn tab(&self, id: WindowId) -> Option<&WindowView> {
        let host = self.workspace()?;
        host.session(host.tab(id)?.session)?.window(id)
    }

    /// The confirmed tab with admitted geometry changes in submission order.
    /// A launch or close can leave the view provisional until its members are known.
    #[must_use]
    pub fn visible_tab(&self, id: WindowId) -> Option<Cow<'_, WindowView>> {
        self.project_window(self.tab(id)?)
    }

    /// Apply pending geometry to a confirmed window. Preserve the provisional view
    /// when a launch or close still leaves its block membership uncertain.
    #[must_use]
    pub fn project_window<'a>(&self, confirmed: &'a WindowView) -> Option<Cow<'a, WindowView>> {
        if self.edits.writes.pending(confirmed.id) {
            return self
                .edits
                .writes
                .visible(confirmed, self.live()?)
                .map(Cow::Owned);
        }
        Some(Cow::Borrowed(confirmed))
    }

    /// Keep the last layout visible but discard provisional layouts and launches.
    pub fn disconnect(&mut self) {
        if let Subscription::Live(live) = &self.subscription {
            self.subscription = Subscription::Cached(Arc::clone(live));
        }
        self.edits.opening.clear();
        self.assignment = None;
        self.pending_session = None;
        self.restored = None;
        self.edits.writes.clear();
    }

    /// Install a snapshot and report the changes from the last accepted view.
    /// A reconnect can resume the last revision, but cannot roll it back.
    pub fn update(&mut self, latest: &Arc<HostSnapshot>) -> Option<SessionChange> {
        let version = &latest.catalog.version;
        let live = self.live();
        if let Some(previous) = self.workspace()
            && !accepts_snapshot(&previous.catalog.version, version, live.is_some())
        {
            return None;
        }
        let same_run = self
            .workspace()
            .is_some_and(|old| old.catalog.version.epoch == version.epoch);
        let continuous = live.is_some() && same_run;

        let previous = mem::replace(
            &mut self.subscription,
            Subscription::Live(Arc::clone(latest)),
        );
        self.labels.observe(previous.workspace(), latest, same_run);
        self.exited.clear();
        self.movement.observe(latest);
        if !same_run || self.run.is_none() {
            self.edits.writes = StructureTracker::new(Arc::clone(&latest.run.order));
            self.run = Some(Arc::clone(&latest.run));
        }
        self.run.as_ref()?.history().observe(latest, Instant::now());
        if continuous {
            self.edits.observe(latest);
        } else if !same_run {
            self.edits.opening.clear();
            self.assignment = None;
            self.pending_session = None;
            self.restored = None;
        }
        Some(SessionChange::new(previous, Arc::clone(latest)))
    }

    /// A new tab can accept a dependent split before its first catalog entry arrives.
    #[must_use]
    pub fn opening(&self, id: WindowId) -> bool {
        self.edits.opening.contains_key(&id)
    }

    /// Only a live host can accept a split in an open or opening tab.
    #[must_use]
    pub fn accepts_split(&self, id: WindowId) -> bool {
        self.live().is_some() && (self.tab(id).is_some() || self.opening(id))
    }

    /// Drop pending changes to a closed tab.
    pub fn forget_tab(&mut self, id: WindowId) {
        self.edits.opening.remove(&id);
        self.edits.writes.retire(id);
    }

    /// Whether this view has an edit that still needs a reply or catalog.
    #[must_use]
    pub fn pending_write(&self, id: WindowId) -> bool {
        self.edits.writes.pending(id)
    }

    /// Count tabs that still need a reply or a catalog update in this view.
    #[must_use]
    pub fn pending_tabs(&self) -> usize {
        self.edits.writes.pending_tabs()
    }

    /// Whether a divider can accept another edit for these exact processes.
    #[must_use]
    pub fn can_resize(&self, id: WindowId, first: &ProcessRef, second: &ProcessRef) -> bool {
        self.edits.writes.can_resize(id, first, second)
    }

    /// Access the active request for a simulated host reply.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub fn write_in_flight(&self, id: WindowId) -> Option<&StructureRequest> {
        self.edits.writes.in_flight(id)
    }

    /// Order external input with commands on this host run.
    #[must_use]
    pub fn input_order(&self) -> Option<&Arc<Order>> {
        self.run.as_ref().map(|run| &run.order)
    }

    /// Settle exactly one admitted write. Ignore responses from older connections.
    pub fn complete(&mut self, reply: Reply) -> Option<Resolution> {
        let (request, completion, result) = match reply {
            Reply::Edited(request, result) => {
                let (completion, result) =
                    self.settle(&request, result.map(EditReceipt::Updated).map(Some))?;
                (request, completion, result.map(|()| Change::Updated))
            }
            Reply::Closed(request, event) => {
                // The close is committed even if this view reconnected or already
                // dropped the window.
                let closed = self.complete_close(request.epoch(), Ok(event), Instant::now())?;
                let completion = self
                    .settle(&request, Ok(None))
                    .map_or(Completion::Settled, |(completion, _)| completion);
                (request, completion, closed.map(Change::Closed))
            }
            Reply::Registered {
                request,
                entry,
                terminal,
                version,
            } => {
                let receipt = if entry.id == request.tab()
                    && terminal.process.boot == request.epoch()
                    && entry.layout.blocks.contains(&terminal.process.block)
                    && request
                        .split_pane()
                        .is_none_or(|pane| pane == terminal.pane)
                {
                    Ok(Some(EditReceipt::Registered {
                        version,
                        process: terminal.process,
                        scope: entry.session.into(),
                    }))
                } else {
                    Err(crate::Error::ReceiptTarget("terminal placement"))
                };
                let (completion, result) = self.settle(&request, receipt)?;
                (
                    request,
                    completion,
                    result.map(|()| Change::Registered {
                        entry: Box::new(entry),
                        terminal,
                    }),
                )
            }
        };
        Some(Resolution {
            window: request.tab(),
            reconcile: result.is_err() || matches!(completion, Completion::Reconcile),
            result,
            next: match completion {
                Completion::Send(ready) => Some(ready),
                _ => None,
            },
            request,
        })
    }

    fn settle(
        &mut self,
        request: &StructureRequest,
        result: Result<Option<EditReceipt>>,
    ) -> Option<(Completion, Result<()>)> {
        let Subscription::Live(host) = &self.subscription else {
            return None;
        };
        self.edits.settle(host, request, result)
    }
}
