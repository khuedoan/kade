//! Serialize writes per tab. The catalog and command replies use separate streams.

mod projection;

use super::StructureEdit;
use crate::host::order::{Order, Position, Turn};
use crate::session::SessionScope;
use crate::{Error, PaneId, Result};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::error::WorkspaceError;
use kade_protocol::api::window::{
    FloatingEdit, LayoutEdit, LayoutError, MAX_PANES_PER_WINDOW, SplitRatio, SplitResize,
};
use kade_protocol::{BootId, ProcessRef, WindowId};
use projection::Projection;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Clones identify the same write. Equal tab names never make two writes interchangeable.
#[derive(Clone)]
pub struct StructureRequest(Arc<Target>);

struct Target {
    tab: WindowId,
    version: CatalogVersion,
    position: Position,
    operation: Operation,
}

impl StructureRequest {
    fn ordered(tab: WindowId, version: CatalogVersion, turn: &Turn, edit: &StructureEdit) -> Self {
        Self(Arc::new(Target {
            tab,
            version,
            position: turn.0.clone(),
            operation: edit.operation(),
        }))
    }

    /// Wait for earlier writes on a worker thread.
    ///
    /// # Errors
    /// Return before sending if the client has discarded this request.
    pub fn wait(&self) -> Result<(), Rejection> {
        self.0
            .position
            .wait()
            .then_some(())
            .ok_or(Rejection::TabChanged)
    }

    /// Tab ID supplied when this change was admitted.
    #[must_use]
    pub fn tab(&self) -> WindowId {
        self.0.tab
    }

    /// Host run to check before sending the change.
    #[must_use]
    pub fn epoch(&self) -> BootId {
        self.version().epoch
    }

    pub(crate) fn version(&self) -> CatalogVersion {
        self.0.version
    }

    /// Return whether the reply belongs to this exact request.
    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The provisional pane placed by this split.
    #[must_use]
    pub fn split_pane(&self) -> Option<PaneId> {
        match self.0.operation {
            Operation::Split(pane) => Some(pane),
            _ => None,
        }
    }

    pub(super) fn closes_panes(&self) -> bool {
        matches!(self.0.operation, Operation::Close)
    }
}

/// Pending changes and the input order for one connected host.
#[derive(Default)]
pub(crate) struct StructureTracker {
    pending: BTreeMap<WindowId, Pending>,
    /// Share this order with the input writers for this host.
    pub(crate) order: Arc<Order>,
}

pub(crate) enum EditReceipt {
    Updated(CatalogVersion),
    Registered {
        version: CatalogVersion,
        process: ProcessRef,
        scope: SessionScope,
    },
}

impl EditReceipt {
    fn confirms_launch(
        &self,
        process: ProcessRef,
        scope: SessionScope,
        current: &CatalogVersion,
    ) -> bool {
        matches!(self, Self::Registered { version, process: source, scope: session }
            if *source == process && *session == scope
                && current.epoch == version.epoch && !current.observes(version))
    }

    fn retire_launch(&mut self, process: ProcessRef) -> bool {
        if let Self::Registered {
            version,
            process: source,
            ..
        } = *self
            && source == process
        {
            *self = Self::Updated(version);
            return true;
        }
        false
    }

    const fn version(&self) -> &CatalogVersion {
        match self {
            Self::Updated(version) | Self::Registered { version, .. } => version,
        }
    }
}

struct Confirmed {
    receipt: EditReceipt,
    projected: Option<Box<Projection>>,
}

enum Operation {
    Create,
    Split(PaneId),
    Edit,
    Close,
}

impl StructureEdit {
    const fn operation(&self) -> Operation {
        match self {
            edit if edit.new_window_scope().is_some() => Operation::Create,
            Self::Open(terminal) => Operation::Split(terminal.pane),
            Self::Close(_) => Operation::Close,
            _ => Operation::Edit,
        }
    }
}

enum Pending {
    Sending {
        request: StructureRequest,
        turn: Turn,
        confirmed: Option<Confirmed>,
        projected: Option<Box<Projection>>,
        queue: VecDeque<(Turn, StructureEdit)>,
    },
    AwaitingCatalog(Confirmed),
}

impl Pending {
    fn waiting(&self, version: &CatalogVersion) -> bool {
        match self {
            Self::Sending { request, .. } => request.epoch() == version.epoch,
            Self::AwaitingCatalog(saved) => {
                let saved = saved.receipt.version();
                saved.epoch == version.epoch && !version.observes(saved)
            }
        }
    }
}

/// Why a proposed workspace change did not enter the host queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Rejection {
    /// There is no live workspace.
    #[error("Reconnect to the host and wait for the workspace to load.")]
    Disconnected,
    /// The selected host does not own this view's catalog.
    #[error("The selected host changed. Select the workspace again.")]
    HostChanged,
    /// The target disappeared, changed owner or already exists.
    #[error("The tab changed. Check the layout before trying again.")]
    TabChanged,
    /// A requested geometry change is invalid for this layout.
    #[error(transparent)]
    InvalidLayout(#[from] LayoutError),
    /// A bounded writer or the tab queue could not accept another change.
    #[error("The host is still applying changes. Wait for it to finish and try again.")]
    Full,
    /// The view is already following a session save.
    #[error("Wait for the current session save to finish.")]
    SessionSavePending,
    /// The session is absent from the live catalog.
    #[error("The session is closed. Select an open session.")]
    SessionClosed,
    /// A supplied name does not meet the session naming rules.
    #[error(
        "Use a session name of 1 to 64 bytes. Remove control characters and surrounding whitespace. Avoid 32-digit hexadecimal names."
    )]
    InvalidSessionName,
}

/// A single-use edit and its reserved position in this host's input order.
#[must_use]
pub struct ReadyEdit {
    request: StructureRequest,
    edit: StructureEdit,
}

impl ReadyEdit {
    /// The token to match with the host's reply.
    #[must_use]
    pub const fn request(&self) -> &StructureRequest {
        &self.request
    }

    pub(crate) const fn edit(&self) -> &StructureEdit {
        &self.edit
    }

    pub(super) fn into_parts(self) -> (StructureRequest, StructureEdit) {
        (self.request, self.edit)
    }
}

/// What the caller must do after proposing a change.
#[must_use]
pub enum Submission {
    /// Start this write in the reserved order.
    Send(ReadyEdit),
    /// Wait for the earlier write to finish.
    Queued,
}

/// Next step after matching a reply to a pending request.
pub(crate) enum Completion {
    /// Start this write in the reserved order.
    Send(ReadyEdit),
    /// Nothing more to do. The catalog confirms any remaining change.
    Settled,
    /// Use the confirmed layout.
    Reconcile,
    /// Drop the provisional tab and its dependent operations.
    OpenFailed,
}

impl StructureEdit {
    fn divider_position(&self, leading: &ProcessRef, trailing: &ProcessRef) -> Option<SplitRatio> {
        let Self::Layout(LayoutEdit::Split(SplitResize::Divider {
            first,
            second,
            ratio,
        })) = self
        else {
            return None;
        };

        (first == leading && second == trailing).then_some(*ratio)
    }

    fn coalesce(&mut self, next: &Self) -> bool {
        match (self, next) {
            (Self::Focus(current), Self::Focus(next)) => {
                if !matches!(next, super::Focus::Window) {
                    *current = *next;
                }
            }
            (
                Self::Layout(LayoutEdit::Split(SplitResize::Divider {
                    first,
                    second,
                    ratio,
                })),
                _,
            ) if let Some(value) = next.divider_position(first, second) => *ratio = value,
            (
                Self::Layout(LayoutEdit::Float(FloatingEdit::Bounds { pane, bounds })),
                Self::Layout(LayoutEdit::Float(FloatingEdit::Bounds {
                    pane: target,
                    bounds: value,
                })),
            ) if pane == target => {
                *bounds = *value;
            }
            _ => return false,
        }

        true
    }
}

impl StructureTracker {
    pub(crate) const fn new(order: Arc<Order>) -> Self {
        Self {
            pending: BTreeMap::new(),
            order,
        }
    }

    /// Cancel outstanding writes and release all queued launch workers.
    pub(crate) fn clear(&mut self) {
        self.pending.clear();
    }

    pub(crate) fn retire(&mut self, id: WindowId) {
        self.pending.remove(&id);
    }

    /// Keep the projected layout while a write or its catalog update is outstanding.
    #[must_use]
    pub(crate) fn pending(&self, id: WindowId) -> bool {
        self.pending.contains_key(&id)
    }

    #[must_use]
    pub(crate) fn pending_tabs(&self) -> usize {
        self.pending.len()
    }

    pub(crate) fn confirms_launch(
        &self,
        process: ProcessRef,
        scope: SessionScope,
        current: &CatalogVersion,
    ) -> bool {
        self.pending.values().any(|pending| {
            let saved = match pending {
                Pending::Sending { confirmed, .. } => confirmed.as_ref(),
                Pending::AwaitingCatalog(saved) => Some(saved),
            };
            saved.is_some_and(|saved| saved.receipt.confirms_launch(process, scope, current))
        })
    }

    pub(crate) fn retire_launch(&mut self, process: ProcessRef) {
        for pending in self.pending.values_mut() {
            let saved = match pending {
                Pending::Sending {
                    confirmed: Some(saved),
                    ..
                }
                | Pending::AwaitingCatalog(saved) => saved,
                Pending::Sending {
                    confirmed: None, ..
                } => continue,
            };
            if saved.receipt.retire_launch(process) {
                return;
            }
        }
    }

    /// Release confirmed edits and discard edits for missing tabs or previous runs.
    pub(crate) fn observe(
        &mut self,
        version: &CatalogVersion,
        still_open: impl Fn(WindowId, &[TerminalBinding]) -> bool,
    ) {
        self.pending
            .retain(|id, pending| pending.waiting(version) && still_open(*id, pending.targets()));
    }

    fn full_queue_tail(&self, id: WindowId) -> Option<&(Turn, StructureEdit)> {
        match self.pending.get(&id)? {
            Pending::Sending { queue, .. } if queue.len() >= MAX_PANES_PER_WINDOW => queue.back(),
            _ => None,
        }
    }

    /// Whether the divider can take a new position, including a coalesced drag.
    #[must_use]
    pub(crate) fn can_resize(&self, id: WindowId, first: &ProcessRef, second: &ProcessRef) -> bool {
        self.full_queue_tail(id).is_none_or(|(turn, last)| {
            turn.last() && last.divider_position(first, second).is_some()
        })
    }

    /// Reserve a turn before exposing any change to the user.
    ///
    /// # Errors
    /// Refuse a change that cannot be ordered after earlier writes.
    pub(crate) fn submit(
        &mut self,
        id: WindowId,
        version: CatalogVersion,
        edit: StructureEdit,
    ) -> Result<Submission, Rejection> {
        if let Some(Pending::Sending { queue, .. }) = self.pending.get_mut(&id) {
            if queue
                .back_mut()
                .is_some_and(|(turn, last)| turn.last() && last.coalesce(&edit))
            {
                return Ok(Submission::Queued);
            }

            if queue.len() >= MAX_PANES_PER_WINDOW {
                return Err(Rejection::Full);
            }

            let Ok(turn) = self.order.command() else {
                return Err(Rejection::Full);
            };
            queue.push_back((turn, edit));
            return Ok(Submission::Queued);
        }

        let Ok(turn) = self.order.command() else {
            return Err(Rejection::Full);
        };
        let confirmed = match self.pending.remove(&id) {
            Some(Pending::AwaitingCatalog(saved)) => Some(saved),
            _ => None,
        };
        let request = StructureRequest::ordered(id, version, &turn, &edit);
        self.pending.insert(
            id,
            Pending::Sending {
                request: request.clone(),
                turn,
                confirmed,
                projected: None,
                queue: VecDeque::new(),
            },
        );

        Ok(Submission::Send(ReadyEdit { request, edit }))
    }

    /// Ignore stale replies. Confirm a write only after its revision appears in the catalog.
    pub(crate) fn complete(
        &mut self,
        finished: &StructureRequest,
        result: Result<Option<EditReceipt>>,
        current: &CatalogVersion,
    ) -> Option<(Completion, Result<()>)> {
        let pending = self.pending.get_mut(&finished.tab())?;
        let Pending::Sending {
            request,
            turn,
            confirmed,
            projected,
            queue,
        } = pending
        else {
            return None;
        };
        if !request.matches(finished) {
            return None;
        }

        let unversioned = matches!(result, Ok(None));
        let outcome = match result {
            Ok(Some(saved)) if saved.version().epoch != current.epoch => {
                queue.clear();
                Err(WorkspaceError::Restarted.into())
            }
            Ok(Some(saved))
                if confirmed.as_ref().is_some_and(|previous| {
                    !saved.version().observes(previous.receipt.version())
                }) =>
            {
                Err(Error::ReceiptRevision)
            }
            Ok(Some(saved)) => {
                *confirmed = Some(Confirmed {
                    receipt: saved,
                    projected: projected.take(),
                });
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        };

        if matches!(request.0.operation, Operation::Create) && outcome.is_err() {
            self.pending.remove(&finished.tab());
            return Some((Completion::OpenFailed, outcome));
        }

        if let Some((reserved, next)) = queue.pop_front() {
            *projected = None;
            *turn = reserved;
            *request = StructureRequest::ordered(finished.tab(), finished.version(), turn, &next);
            return Some((
                Completion::Send(ReadyEdit {
                    request: request.clone(),
                    edit: next,
                }),
                outcome,
            ));
        }

        if let Some(saved) = confirmed.take()
            && saved.receipt.version().epoch == current.epoch
            && !current.observes(saved.receipt.version())
        {
            *pending = Pending::AwaitingCatalog(saved);
            return Some((Completion::Settled, outcome));
        }

        self.pending.remove(&finished.tab());
        let action = if unversioned {
            Completion::Settled
        } else {
            Completion::Reconcile
        };
        Some((action, outcome))
    }

    /// Current request, if the host still owes a reply for this tab.
    #[must_use]
    pub(crate) fn in_flight(&self, id: WindowId) -> Option<&StructureRequest> {
        match self.pending.get(&id)? {
            Pending::Sending { request, .. } => Some(request),
            Pending::AwaitingCatalog(_) => None,
        }
    }
}

#[cfg(test)]
mod tests;
