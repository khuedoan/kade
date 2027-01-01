//! Serialize file edits per tab. A catalog echo can arrive before the write reply.
use super::file_panes::FilePane;
use super::{Content, TabView, WorkspaceView};
use crate::layout::{CheckedLayout, Layout};
use crate::window::Desktop;
use gpui::{AppContext as _, Context};
use kade_client::PaneId;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::{FileWindow, WindowLayout};
use kade_protocol::{BlockId, WindowId};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct FileSync {
    applied: BTreeMap<WindowId, u64>,
    writes: BTreeMap<WindowId, Write>,
}

impl FileSync {
    pub(super) fn restart(&mut self) {
        self.writes.clear();
        for revision in self.applied.values_mut() {
            *revision = 0;
        }
    }
}

struct Write {
    closing: bool,
    receipt: Option<CatalogVersion>,
    dirty: bool,
}

impl WorkspaceView {
    fn file_window(&self, tab: &TabView) -> Option<FileWindow> {
        let ids = tab.layout.ordered_panes();
        let mut files = BTreeMap::new();
        let mut blocks = Vec::with_capacity(ids.len());
        let mut focused = None;
        for &id in &ids {
            if let Some(file) = self.file_block(id) {
                files.insert(file.block, file.selected().path().to_string());
                if tab.layout.focused() == Some(id) {
                    focused = Some(file.block);
                }
                blocks.push(file.block);
            } else {
                blocks.push(self.panes().get(&id)?.process?.block);
            }
        }
        if files.is_empty() {
            return None;
        }
        Some(FileWindow {
            id: tab.id,
            session: self.tab_session(tab),
            revision: 0,
            files,
            focused,
            layout: WindowLayout {
                name: tab.name.clone(),
                automatic_name: tab.automatic_name,
                tree: tab.layout.share(&ids)?,
                floating: tab.layout.share_floating(&ids),
                blocks,
            },
        })
    }

    fn file_tab(&mut self, view: &FileWindow) -> Option<usize> {
        if let Some(index) = self.tabs.position(view.id) {
            return Some(index);
        }
        if self.catalog.tab(view.id).is_some() {
            return None;
        }
        let mut tab = TabView::new(view.layout.name.clone());
        tab.id = view.id;
        tab.session = view.session;
        tab.automatic_name = view.layout.automatic_name;
        if self.tabs.len() == 1 && self.layout().is_empty() && self.active_editor().is_none() {
            self.tabs[0] = tab;
            return Some(0);
        }
        if !self.can_add_tab() {
            return None;
        }
        self.tabs.push(tab);
        Some(self.tabs.len() - 1)
    }

    fn remove_files(&mut self, index: usize, keep: impl Fn(BlockId) -> bool) {
        let layout = &mut self.tabs[index].layout;
        self.blocks
            .files
            .retain(|id, file| !layout.contains(*id) || keep(file.block));
        layout.retain(|id| {
            self.blocks.terminals.contains_key(&id) || self.blocks.files.contains_key(&id)
        });
    }

    fn restore_files(&mut self, view: &FileWindow, cx: &mut Context<Desktop>) -> bool {
        let Some(index) = self.file_tab(view) else {
            return false;
        };
        let layout = &self.tabs[index].layout;
        let mut local = BTreeMap::new();
        for id in layout.ordered_panes() {
            if let Some(file) = self.file_block(id) {
                local.insert(file.block, id);
            } else if let Some(process) = self.panes().get(&id).and_then(|pane| pane.process) {
                local.insert(process.block, id);
            } else {
                return false;
            }
        }
        if view
            .layout
            .blocks
            .iter()
            .any(|id| !view.files.contains_key(id) && !local.contains_key(id))
        {
            return false;
        }
        let previous = layout.focused();
        let zoomed = layout.zoomed();
        self.remove_files(index, |id| view.files.contains_key(&id));
        for (&block, path) in &view.files {
            let id = *local
                .entry(block)
                .or_insert_with(|| self.allocate_pane_id());
            if self
                .file_block(id)
                .is_some_and(|file| file.selected().path().as_ref() == path)
            {
                continue;
            }
            let file = FilePane::load(block, path, self.host.clone(), cx);
            if let Some(old) = self.blocks.files.get_mut(&id) {
                *old = file;
            } else {
                self.blocks.insert(id, Content::File(file));
            }
        }
        let ids: Vec<PaneId> = view
            .layout
            .blocks
            .iter()
            .map(|block| local[block])
            .collect();
        let mut next = Layout::new();
        CheckedLayout::new(&view.layout)
            .expect("validated file layout")
            .apply(&mut next, &ids, |_| false);
        if let Some(tab) = self.catalog.tab(view.id)
            && let Some(terminals) = tab
                .layout
                .blocks
                .iter()
                .map(|block| local.get(block).copied())
                .collect::<Option<Vec<_>>>()
            && let Some(shared) = CheckedLayout::new(&tab.layout)
        {
            shared.apply(&mut next, &terminals, |id| {
                self.blocks.files.contains_key(&id)
            });
        }
        let focus = view
            .focused
            .map(|id| local[&id])
            .or_else(|| {
                let tab = self.catalog.tab(view.id)?;
                local.get(&tab.layout.blocks[tab.focused_index()?]).copied()
            })
            .or_else(|| previous.filter(|id| next.contains(*id)));
        if let Some(id) = focus {
            next.sync_focus(id, zoomed && next.has_splits());
        }
        self.tabs[index].layout = next;
        true
    }
}

impl Desktop {
    pub(crate) fn publish_files(&mut self, id: WindowId, cx: &Context<Self>) {
        if !self.workspace.view.native_io() {
            return;
        }
        if let Some(write) = self.workspace.file_sync.writes.get_mut(&id) {
            write.dirty = true;
            return;
        }
        let Some(catalog) = self.workspace.catalog.live() else {
            self.feedback
                .defer("File changes are local while disconnected.");
            return;
        };
        let at = CatalogVersion {
            epoch: catalog.version.epoch,
            revision: catalog
                .file_windows
                .iter()
                .find(|view| view.id == id)
                .map_or(0, |view| view.revision),
        };
        let tab = self
            .workspace
            .tabs
            .position(id)
            .map(|index| &self.workspace.tabs[index]);
        let content = tab.and_then(|tab| self.workspace.file_window(tab));
        if content.is_none()
            && tab.is_some_and(|tab| {
                tab.layout
                    .pane_ids()
                    .iter()
                    .any(|id| self.workspace.file_block(*id).is_some())
            })
        {
            self.feedback
                .defer("Wait for the shell to start before sharing the file layout.");
            return;
        }
        if content.is_none() && at.revision == 0 {
            return;
        }
        let host = self.workspace.host.clone();
        self.workspace.file_sync.writes.insert(
            id,
            Write {
                closing: content.is_none(),
                receipt: None,
                dirty: false,
            },
        );
        let task = cx.background_spawn(async move { host.edit_files(id, at, content) });
        Self::on_ready(cx, task, move |app, result, cx| {
            if app
                .workspace
                .catalog
                .workspace()
                .is_none_or(|state| state.catalog.version.epoch != at.epoch)
            {
                return;
            }
            match result {
                Ok(version) => {
                    if let Some(write) = app.workspace.file_sync.writes.get_mut(&id) {
                        write.receipt = Some(version);
                    }
                    app.sync_file_windows(cx);
                }
                Err(error) => {
                    app.workspace.file_sync.writes.remove(&id);
                    app.workspace.file_sync.applied.remove(&id);
                    app.sync_file_windows(cx);
                    app.feedback
                        .show(format!("Cannot share file layout. {error}"), cx);
                }
            }
        })
        .detach();
    }

    pub(crate) fn sync_file_windows(&mut self, cx: &mut Context<Self>) {
        let Some(catalog) = self.workspace.catalog.live() else {
            return;
        };
        let version = catalog.version;
        let windows = catalog.file_windows.clone();
        let mut retry = Vec::new();
        let sync = &mut self.workspace.file_sync;
        sync.writes.retain(|&id, write| {
            let Some(receipt) = write.receipt.filter(|receipt| version.observes(receipt)) else {
                return true;
            };
            let current = windows
                .iter()
                .find(|view| view.id == id)
                .map(|view| view.revision);
            let expected = (!write.closing).then_some(receipt.revision);
            if write.dirty && current == expected {
                retry.push(id);
            } else if current.is_none() && !write.closing {
                // A peer closed the tab before our first edit appeared in the catalog.
                sync.applied.insert(id, receipt.revision);
            }
            false
        });
        for id in retry {
            self.publish_files(id, cx);
        }
        let previous = self.workspace.layout().focused();
        let removed: Vec<_> = self
            .workspace
            .file_sync
            .applied
            .keys()
            .copied()
            .filter(|id| {
                !self.workspace.file_sync.writes.contains_key(id)
                    && !windows.iter().any(|view| view.id == *id)
            })
            .collect();
        for id in removed {
            self.workspace.file_sync.applied.remove(&id);
            if let Some(index) = self.workspace.tabs.position(id) {
                self.workspace.remove_files(index, |_| false);
                if let Some(active) = self.workspace.finish_block_close(index) {
                    self.show_tab(active, cx);
                }
            }
        }
        for view in windows {
            let sync = &self.workspace.file_sync;
            if !sync.writes.contains_key(&view.id)
                && sync.applied.get(&view.id) != Some(&view.revision)
                && self.workspace.restore_files(&view, cx)
            {
                self.workspace
                    .file_sync
                    .applied
                    .insert(view.id, view.revision);
            }
        }
        if previous != self.workspace.layout().focused() {
            self.workspace
                .reconcile_layout_focus(&mut self.input, &mut self.overlay, previous);
            self.workspace
                .send_terminal_focus(&self.settings, &self.machines, cx);
        }
        cx.notify();
    }
}
