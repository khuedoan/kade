//! Local file splits travel with their terminal. Only the terminal tree is shared or saved.

use crate::blocks::preview::FileView;
use crate::layout::{Divider, Layout};
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::PaneId;
use kade_preview::navigation::{Selection, Step};
use kade_protocol::api::window::{PanePlacement, SplitPlacement, SplitPolicy};
use std::borrow::Cow;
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

    pub(crate) fn folder(&self) -> Option<&str> {
        let path = self.selected().path();
        let (parent, _) = path.rsplit_once('/')?;
        Some(if parent.is_empty() {
            &path[..1]
        } else {
            parent
        })
    }

    pub(crate) fn label(&self) -> &str {
        let path = self.selected().path();
        path.rsplit('/').next().unwrap_or(path)
    }
}

impl Branch {
    fn attach(
        &mut self,
        target: PaneId,
        id: PaneId,
        side: impl Into<SplitPlacement>,
        file: FilePane,
    ) {
        self.layout.focus_pane(target);
        self.layout.insert_pane(id, side, SplitPolicy::AnchorOnly);
        self.files.insert(id, file);
    }
}

impl FilePanes {
    fn branch(&mut self, anchor: PaneId) -> &mut Branch {
        self.branches.entry(anchor).or_insert_with(|| {
            let mut layout = Layout::new();
            layout.add_pane(anchor);
            Branch {
                layout,
                files: BTreeMap::new(),
            }
        })
    }

    fn take(&mut self, id: PaneId) -> Option<(FilePane, PaneId)> {
        let anchor = self.anchor(id);
        let branch = self.branches.get_mut(&anchor)?;
        let file = branch.files.remove(&id)?;
        branch.layout.retain(|pane| pane != id);
        let focus = branch.layout.focused()?;
        if branch.files.is_empty() {
            self.branches.remove(&anchor);
        }
        Some((file, focus))
    }

    fn place(&mut self, pane: PaneId, target: PaneId, placement: PanePlacement) -> bool {
        let destination = self.anchor(target);
        if self.anchor(pane) == destination {
            return self.branches.get_mut(&destination).is_some_and(|branch| {
                branch
                    .layout
                    .place(pane, target, placement, SplitPolicy::AnchorOnly)
                    .is_some()
            });
        }

        let Some(side) = placement.split_placement() else {
            return false;
        };
        let Some((file, _)) = self.take(pane) else {
            return false;
        };

        self.branch(destination).attach(target, pane, side, file);
        true
    }

    pub(crate) fn terminal_divider(&self, mut divider: Divider) -> Option<Divider> {
        divider.first = self.anchor(divider.first);
        divider.second = self.anchor(divider.second);
        (divider.first != divider.second).then_some(divider)
    }

    pub(super) fn resize_branch(&mut self, divider: Divider, offset: i32) {
        let anchor = self.anchor(divider.first);
        if let Some(branch) = self.branches.get_mut(&anchor) {
            branch.layout.resize_divider(divider, offset);
        }
    }

    pub(crate) fn has_branch(&self, anchor: PaneId) -> bool {
        self.branches.contains_key(&anchor)
    }

    pub(super) fn remove_anchor(&mut self, anchor: PaneId) {
        self.branches.remove(&anchor);
    }

    pub(crate) fn get(&self, id: PaneId) -> Option<&FilePane> {
        self.branches
            .values()
            .find_map(|branch| branch.files.get(&id))
    }

    fn get_mut(&mut self, id: PaneId) -> Option<&mut FilePane> {
        self.branches
            .values_mut()
            .find_map(|branch| branch.files.get_mut(&id))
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

    pub(crate) fn focused(&self, anchor: PaneId) -> Target {
        self.branches
            .get(&anchor)
            .and_then(|branch| branch.layout.focused())
            .filter(|&id| id != anchor)
            .map_or(Target::Terminal(anchor), Target::File)
    }

    pub(crate) fn expand<'a>(&self, base: &'a Layout) -> Cow<'a, Layout> {
        if self.branches.keys().any(|&anchor| base.contains(anchor)) {
            Cow::Owned(self.expand_owned(base.clone()))
        } else {
            Cow::Borrowed(base)
        }
    }

    pub(crate) fn expand_owned(&self, mut layout: Layout) -> Layout {
        for (&anchor, branch) in &self.branches {
            layout.expand(anchor, &branch.layout);
        }
        layout
    }
}

impl Desktop {
    pub(crate) fn open_preview_pane(&mut self, cx: &mut Context<Self>) {
        let Some(anchor) = self.workspace.focused_pane() else {
            return;
        };
        let Some(selection) = self.previews.preview.take() else {
            return;
        };

        self.cancel_pane_drag();
        let (width, height) = self.grid.pane_viewport.size;
        let axis = self
            .workspace
            .best_fit_axis(&self.settings, &self.sidebar, width, height);
        let id = self.workspace.allocate_pane_id();
        if self.workspace.layout().zoomed() {
            self.workspace.toggle_zoom();
        }
        self.workspace
            .file_panes
            .branch(anchor)
            .attach(anchor, id, axis, FilePane { selection });
        self.focus_id(id, cx);
    }

    pub(crate) fn close_file_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if !self
            .workspace
            .layout()
            .contains(self.workspace.file_panes.anchor(id))
        {
            return;
        }
        self.cancel_pane_drag();
        let Some((_, next)) = self.workspace.file_panes.take(id) else {
            return;
        };
        if self.workspace.layout().zoomed() && !self.workspace.display_layout().has_splits() {
            self.workspace.toggle_zoom();
        }
        self.focus_id(next, cx);
    }
}

impl WorkspaceView {
    pub(crate) const fn file_panes(&self) -> &FilePanes {
        &self.file_panes
    }

    pub(crate) fn step_file_pane(&mut self, id: PaneId, step: Step, cx: &mut Context<Desktop>) {
        let Some(file) = self.file_panes.get_mut(id) else {
            return;
        };

        file.selection
            .step(step, |path| FileView::load(self.host.clone(), path, cx));
    }

    pub(crate) fn place_file_pane(
        &mut self,
        pane: PaneId,
        target: PaneId,
        placement: PanePlacement,
    ) -> bool {
        if pane == target
            || !self.layout().contains(self.file_panes.anchor(pane))
            || !self.layout().contains(self.file_panes.anchor(target))
        {
            return false;
        }

        self.file_panes.place(pane, target, placement)
    }

    pub(crate) fn pane_target(&self) -> Option<Target> {
        self.layout()
            .focused()
            .map(|anchor| self.file_panes.focused(anchor))
    }

    pub(crate) fn focused_display_pane(&self) -> Option<PaneId> {
        self.pane_target().map(Target::id)
    }

    pub(crate) fn display_layout(&self) -> Cow<'_, Layout> {
        self.file_panes.expand(self.layout())
    }
}
