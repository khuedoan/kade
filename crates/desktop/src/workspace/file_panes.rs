use crate::blocks::preview::FileView;
use crate::connection::Host;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::PaneId;
use kade_client::api::request_id;
use kade_preview::navigation::{Selection, Step};
use kade_protocol::BlockId;
use std::sync::Arc;

pub(crate) type Target = super::Content<PaneId, PaneId>;

pub(crate) struct FilePane {
    pub(super) block: BlockId,
    selection: Selection<FileView>,
}

impl FilePane {
    pub(super) fn load(block: BlockId, path: &str, host: Host, cx: &mut Context<Desktop>) -> Self {
        let selection = Selection::open(Arc::from([Arc::from(path)]), 0, |path| {
            FileView::load(host, path, cx)
        })
        .expect("one file");
        Self { block, selection }
    }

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

impl Desktop {
    pub(crate) fn open_file_pane(
        &mut self,
        selection: Selection<FileView>,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = self.workspace.layout().focused() else {
            self.feedback.show("Open a pane before adding a file.", cx);
            return;
        };

        self.cancel_pane_drag();
        let (width, height) = self.grid.pane_viewport.size;
        let axis = self
            .workspace
            .best_fit_axis(&self.settings, &self.sidebar, width, height);
        let id = self.workspace.allocate_pane_id();
        self.workspace.blocks.insert(
            id,
            super::Content::File(FilePane {
                block: BlockId(request_id().0),
                selection,
            }),
        );
        self.input
            .leave_pane(&mut self.workspace, &mut self.overlay, Some(anchor));
        let policy = self.workspace.split_policy(&self.settings);
        let layout = self.workspace.layout_mut();
        layout.insert_pane(id, axis, policy);
        layout.place_split(anchor, None);
        self.focus_id(id, cx);
        self.publish_files(self.workspace.tabs.current().id, cx);
    }

    pub(crate) fn close_file_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if !self.workspace.layout().contains(id) || self.workspace.file_block(id).is_none() {
            return;
        }
        self.cancel_pane_drag();
        let window = self.workspace.tabs.current().id;
        let index = self.workspace.tabs.active();
        let layout = &mut self.workspace.tabs[index].layout;
        self.workspace.blocks.close(id, Some(layout));
        if let Some(next) = layout.focused() {
            self.focus_id(next, cx);
        } else {
            if let Some(active) = self.workspace.finish_block_close(index) {
                self.show_tab(active, cx);
                self.publish_selection();
            }
            self.focus_after_exit(cx);
        }
        self.publish_files(window, cx);
        self.workspace.save();
        cx.notify();
    }
}

impl WorkspaceView {
    pub(crate) fn file_block(&self, id: PaneId) -> Option<&FilePane> {
        self.blocks.files.get(&id)
    }

    pub(crate) fn step_file_pane(&mut self, id: PaneId, step: Step, cx: &mut Context<Desktop>) {
        let Some(file) = self.blocks.files.get_mut(&id) else {
            return;
        };

        file.selection
            .step(step, |path| FileView::load(self.host.clone(), path, cx));
    }

    pub(crate) fn target(&self, id: PaneId) -> Target {
        if self.blocks.files.contains_key(&id) {
            Target::File(id)
        } else {
            Target::Terminal(id)
        }
    }

    pub(crate) fn pane_target(&self) -> Option<Target> {
        self.layout().focused().map(|id| self.target(id))
    }
}
