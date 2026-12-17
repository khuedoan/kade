//! Match each ordered change to a single host reply.

use super::{Admission, Focus, NewTerminal, PaneClose, ReadyEdit, StructureEdit, StructureRequest};
use crate::host::Host;
use crate::workspace::Closed;
use crate::workspace::close::CloseEvent;
use crate::{Error, PaneBinding, PaneId, Result};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::{LayoutEdit, WindowView};
use kade_protocol::terminal::Geometry;
use kade_protocol::{ProcessRef, WindowId};

/// A worker returns the same request token it received at admission.
pub enum Reply {
    /// The confirmed revision or an error.
    Edited(StructureRequest, Result<CatalogVersion>),
    /// Launch and placement succeeded together.
    Registered {
        /// The admission token.
        request: StructureRequest,
        /// Local viewer key and the new process.
        terminal: PaneBinding,
        /// The host's destination window.
        entry: WindowView,
        /// The commit revision.
        version: CatalogVersion,
    },
    /// Close and admission confirmation share the same token.
    Closed(StructureRequest, CloseEvent),
}

/// A committed change visible to the application.
pub enum Change {
    /// Only the confirmed revision changed.
    Updated,
    /// Bind a newly placed terminal to its viewer.
    Registered {
        /// Confirmed destination window.
        entry: Box<WindowView>,
        /// Local viewer key and current process identity.
        terminal: PaneBinding,
    },
    /// The client recorded a close against the current host run.
    Closed(Closed),
}

/// Presentation effects and further work after matching a reply to its request.
#[must_use]
pub struct Resolution {
    /// Window addressed by the original request.
    pub window: WindowId,
    /// Whether to display the current projected layout again.
    pub reconcile: bool,
    /// Accepted change or reason for rejection.
    pub result: Result<Change>,
    /// The next turn, if one is ready.
    pub next: Option<ReadyEdit>,
    pub(crate) request: StructureRequest,
}

impl Resolution {
    /// The provisional pane and request to recover before the next write.
    #[must_use]
    pub fn rejected_split(&self) -> Option<(PaneId, &StructureRequest)> {
        self.result.as_ref().err()?;
        Some((self.request.split_pane()?, &self.request))
    }

    /// Whether the failed write can hold close input.
    #[must_use]
    pub fn rejected_close(&self) -> bool {
        self.result.is_err() && self.request.closes_panes()
    }
}

#[must_use]
pub(crate) enum Handoff {
    Viewer,
    Worker(WorkerEdit),
}

pub(crate) enum WorkerEdit {
    Layout(StructureRequest, LayoutEdit),
    Focus(StructureRequest, Focus),
    Close(StructureRequest, Vec<PaneClose>),
    Canceled(StructureRequest),
}

impl ReadyEdit {
    pub(crate) fn dispatch(
        self,
        host: &Host,
        grid: impl FnOnce(PaneId) -> Geometry,
        anchor: impl FnOnce(PaneId) -> Option<ProcessRef>,
    ) -> Handoff {
        let (request, edit) = self.into_parts();
        let NewTerminal {
            pane,
            target,
            admission,
        } = match edit {
            StructureEdit::Layout(edit) => {
                return Handoff::Worker(WorkerEdit::Layout(request, edit));
            }
            StructureEdit::Focus(focus) => {
                return Handoff::Worker(WorkerEdit::Focus(request, focus));
            }
            StructureEdit::Close(items) => {
                return Handoff::Worker(WorkerEdit::Close(request, items));
            }
            StructureEdit::Open(terminal) => terminal,
        };
        let target = target.resolve(anchor);
        match admission.send(Admission {
            host: host.clone(),
            request,
            grid: grid(pane),
            target,
        }) {
            Ok(()) => Handoff::Viewer,
            Err(error) => Handoff::Worker(WorkerEdit::Canceled(error.0.request)),
        }
    }
}

impl WorkerEdit {
    /// Execute on a worker and return the reply to the originating session.
    #[must_use]
    pub(crate) fn execute(self, host: &Host) -> Reply {
        let (request, result) = match self {
            Self::Layout(request, edit) => {
                let result = host.edit_layout(&request, edit);
                (request, result)
            }
            Self::Focus(request, focus) => {
                let result = host.focus(&request, focus);
                (request, result)
            }
            Self::Close(request, items) => match host.close_panes(&request, items) {
                Ok(event) => return Reply::Closed(request, event),
                Err(error) => (request, Err(error)),
            },
            Self::Canceled(request) => (request, Err(Error::Canceled("Pane launch"))),
        };
        Reply::Edited(request, result)
    }
}
