//! A view reserves a launch before it can start the matching terminal viewer.

use super::{StructureEdit, StructureRequest};
use crate::api::request_id;
use crate::host::Host;
use crate::session::{SessionScope, ViewId};
use crate::{Error, PaneId, Result};
use kade_protocol::api::block::{PaneSplit, PaneTarget};
use kade_protocol::api::framing::launch;
use kade_protocol::api::window::{FloatingBounds, SplitDirection};
use kade_protocol::terminal::Geometry;
use kade_protocol::{BootId, ProcessRef, WindowId};
use std::sync::mpsc;

/// How the host chooses a new window's starting directory.
pub enum LaunchDirectory {
    /// Use the host's initial directory.
    Default,
    /// Start in an explicit directory on the host.
    Path(String),
    /// Follow the working directory of this process in the same session.
    Inherit(ProcessRef),
}

/// A split anchor is a local pane until the preceding launch finishes.
pub enum LaunchTarget<A> {
    /// Create the first terminal in a window.
    Window {
        /// Owner of the new window.
        session: SessionScope,
        /// Source of the terminal's working directory.
        directory: LaunchDirectory,
    },
    /// Add a pane to an existing or opening window.
    Split {
        /// The pane to split.
        anchor: A,
        /// Which side receives the new pane.
        direction: SplitDirection,
        /// Position for a floating pane.
        bounds: Option<FloatingBounds>,
    },
}

pub(crate) struct NewTerminal {
    pub(super) pane: PaneId,
    pub(super) target: LaunchTarget<PaneId>,
    pub(super) admission: mpsc::Sender<Admission>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LaunchBinding {
    pub(crate) view: ViewId,
    pub(crate) window: WindowId,
    pub(crate) boot: BootId,
}

pub(crate) struct Admission {
    pub(crate) host: Host,
    pub(crate) request: StructureRequest,
    pub(crate) grid: Geometry,
    pub(crate) target: Result<LaunchTarget<ProcessRef>>,
}

impl StructureEdit {
    pub(crate) const fn open(
        pane: PaneId,
        target: LaunchTarget<PaneId>,
        admission: mpsc::Sender<Admission>,
    ) -> Self {
        Self::Open(NewTerminal {
            pane,
            target,
            admission,
        })
    }

    pub(crate) const fn new_window_scope(&self) -> Option<SessionScope> {
        match self {
            Self::Open(NewTerminal {
                target: LaunchTarget::Window { session, .. },
                ..
            }) => Some(*session),
            _ => None,
        }
    }
}

impl LaunchTarget<PaneId> {
    pub(super) fn resolve(
        self,
        lookup: impl FnOnce(PaneId) -> Option<ProcessRef>,
    ) -> Result<LaunchTarget<ProcessRef>> {
        Ok(match self {
            Self::Window { session, directory } => LaunchTarget::Window { session, directory },
            Self::Split {
                anchor,
                direction,
                bounds,
            } => LaunchTarget::Split {
                anchor: lookup(anchor).ok_or(Error::SplitAnchor)?,
                direction,
                bounds,
            },
        })
    }
}

impl LaunchTarget<ProcessRef> {
    pub(crate) fn request(
        self,
        request: &StructureRequest,
        name: &str,
        grid: Geometry,
    ) -> launch::Request {
        let id = request.tab();
        let (target, cwd) = match self {
            Self::Window { session, directory } => {
                let (cwd, inherit_from) = match directory {
                    LaunchDirectory::Default => (None, None),
                    LaunchDirectory::Path(path) => (Some(path), None),
                    LaunchDirectory::Inherit(process) => (None, Some(process)),
                };
                (
                    PaneTarget::NewWindow {
                        id,
                        session: session.id(),
                        inherit_from,
                    },
                    cwd,
                )
            }
            Self::Split {
                anchor,
                direction,
                bounds,
            } => (
                PaneTarget::Split(PaneSplit {
                    id,
                    pane: name.to_owned(),
                    anchor: anchor.into(),
                    direction,
                    percent: None,
                    bounds,
                }),
                None,
            ),
        };
        launch::Request::new(request.epoch(), request_id(), target, cwd, grid)
    }
}
