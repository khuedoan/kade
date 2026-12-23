//! Local file splits travel with their terminal. Only the terminal tree is shared or saved.

use crate::blocks::preview::FileView;
use crate::layout::{Divider, Layout};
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
