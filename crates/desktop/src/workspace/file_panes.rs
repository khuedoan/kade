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
    pub(crate) fn get(&self, id: PaneId) -> Option<&FilePane> {
        self.branches
            .values()
            .find_map(|branch| branch.files.get(&id))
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
}
