//! Local file splits travel with their terminal. Only the terminal tree is shared or saved.

use crate::blocks::preview::FileView;
use crate::layout::{Divider, Layout};
use crate::workspace::WorkspaceView;
use kade_client::PaneId;
use kade_preview::navigation::{Selection, Step};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Terminal(PaneId),
    File(PaneId),
}

impl Target {
    pub(crate) const fn id(self) -> PaneId {
        match self {
            Self::Terminal(id) | Self::File(id) => id,
        }
    }
}

#[derive(Default)]
pub(crate) struct FilePanes {
    branches: BTreeMap<PaneId, Branch>,
}

struct Branch {
    layout: Layout,
    files: BTreeMap<PaneId, FilePane>,
}

pub(crate) struct FilePane {
    selection: Selection<FileView>,
}

impl FilePane {
    pub(crate) const fn selected(&self) -> &Selection<FileView> {
        &self.selection
    }

    pub(crate) fn label(&self) -> &str {
        let path = self.selected().path();
        path.rsplit('/').next().unwrap_or(path)
    }
}

impl FilePanes {
    pub(super) fn remove_anchor(&mut self, anchor: PaneId) {
        self.branches.remove(&anchor);
    }

    pub(crate) fn get(&self, id: PaneId) -> Option<&FilePane> {
        self.branches
            .values()
            .find_map(|branch| branch.files.get(&id))
    }

    pub(crate) fn anchor(&self, id: PaneId) -> PaneId {
        self.branches
            .iter()
            .find_map(|(&anchor, branch)| branch.files.contains_key(&id).then_some(anchor))
            .unwrap_or(id)
    }

    pub(super) fn select(&mut self, anchor: PaneId, id: PaneId) {
        if let Some(branch) = self.branches.get_mut(&anchor) {
            branch.layout.focus_pane(id);
        }
    }

    fn focused(&self, anchor: PaneId) -> Target {
        self.branches
            .get(&anchor)
            .and_then(|branch| branch.layout.focused())
            .filter(|&id| id != anchor)
            .map_or(Target::Terminal(anchor), Target::File)
    }
}

impl WorkspaceView {
    pub(crate) fn pane_target(&self) -> Option<Target> {
        self.layout()
            .focused()
            .map(|anchor| self.file_panes.focused(anchor))
    }

    pub(crate) fn focused_display_pane(&self) -> Option<PaneId> {
        self.pane_target().map(Target::id)
    }
}
