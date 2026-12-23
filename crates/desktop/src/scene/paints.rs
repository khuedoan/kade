//! Count real paints separately from GPUI replays in one in-memory workspace.

use super::Workspace;
use kade_client::PaneId;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Completed paint calls since this scene was last sampled.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct SurfacePaints {
    /// Terminal bodies, indexed by pane identity.
    pub panes: BTreeMap<PaneId, u64>,
    /// Scrollable tab lists, excluding toolbar, search editor and footer.
    pub tab_lists: u64,
}

#[derive(Clone, Default)]
pub(crate) struct Paints(Rc<RefCell<Draw>>);

#[derive(Default)]
struct Draw {
    counts: SurfacePaints,
    #[cfg(feature = "visual-tests")]
    reference: bool,
}

impl PartialEq for Paints {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
