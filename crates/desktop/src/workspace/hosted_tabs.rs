use super::MAX_LOCAL_TABS;
use crate::layout::CheckedLayout;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::workspace::{TabView, WorkspaceView};
use gpui::Context;
use kade_client::{PaneBinding, PaneId};
use kade_protocol::api::window::WindowView;
use kade_protocol::{BlockId, ProcessRef};
use std::borrow::Cow;

enum Member {
    Attached(PaneId),
    New {
        name: String,
        title: String,
        process: ProcessRef,
    },
}

impl Desktop {
    pub(crate) fn update_hosted_layout(&mut self, entry: &WindowView) -> bool {
        let changed =
            self.workspace
                .apply_hosted_window(&self.settings, entry, LayoutFocus::FollowHost);
        if changed && entry.id == self.workspace.tabs.current().id {
            self.cancel_pane_drag();
        }
        changed
    }

    pub(crate) fn open_shared_tab(
        &mut self,
        entry: WindowView,
        focus: Option<BlockId>,
        cx: &Context<Self>,
    ) {
        if let Some(index) = self.load_shared_tab(entry, focus) {
            self.show_tab(index, cx);
            if focus.is_some() {
                self.publish_selection();
            } else {
                self.publish_window();
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn show_handoff_pane(
        &mut self,
        process: ProcessRef,
        cx: &mut Context<Self>,
    ) -> bool {
        let catalog = &self.workspace.catalog;
        let Some(name) = catalog.process_name(process) else {
            return false;
        };
        let Some(entry) = catalog.owner(process.block).cloned() else {
            return false;
        };
        if catalog.pending_write(entry.id)
            || self
                .workspace
                .attached_pane(name)
                .is_some_and(|id| self.workspace.panes[&id].process != Some(process))
        {
            return false;
        }

        let previous = self.workspace.layout().focused();
        let session = entry.session;
        let Some((index, Some(pane))) = self.workspace.attach_hosted_tab(
            &self.settings,
            &mut self.input,
            entry,
            Some(process.block),
        ) else {
            return false;
        };

        self.workspace.follow_tab_scope(&mut self.input, session);
        self.workspace.tabs[index].layout.reveal_pane(pane);
        self.workspace.file_panes.select(pane, pane);
        self.workspace
            .reconcile_layout_focus(&mut self.input, &mut self.overlay, previous);
        self.show_tab(index, cx);
        cx.notify();
        true
    }

    pub(crate) fn load_shared_tab(
        &mut self,
        entry: WindowView,
        focus: Option<BlockId>,
    ) -> Option<usize> {
        let previous = self.workspace.layout().focused();
        let (index, preferred) =
            self.workspace
                .attach_hosted_tab(&self.settings, &mut self.input, entry, focus)?;
        if let Some(pane) = preferred
            && self.raise_floating_pane(index, pane)
        {
            self.workspace.file_panes.select(pane, pane);
            self.workspace.tabs[index].layout.focus_visible_pane(pane);
        }
        self.workspace
            .reconcile_layout_focus(&mut self.input, &mut self.overlay, previous);
        Some(index)
    }
}

#[derive(Clone, Copy)]
pub(super) enum LayoutFocus {
    FollowHost,
    Preserve,
}

impl WorkspaceView {
    pub(super) fn apply_hosted_window(
        &mut self,
        settings: &Settings,
        entry: &WindowView,
        focus: LayoutFocus,
    ) -> bool {
        let Some(index) = self.tabs.position(entry.id) else {
            return false;
        };
        let tab = &entry.layout;
        let Some(layout) = CheckedLayout::new(tab) else {
            return false;
        };
        let mut unmatched = self.tabs[index].layout.pane_ids();
        if index != self.tabs.active() && unmatched.len() != tab.blocks.len() {
            return false;
        }
        let Some(members) = self.members(&tab.blocks) else {
            return false;
        };
        if members
            .iter()
            .any(|member| matches!(member, Member::Attached(id) if !unmatched.remove(id)))
            || !unmatched.is_empty()
        {
            return false;
        }

        let ids = self.resolve_members(settings, members);
        let current = &mut self.tabs[index].layout;
        let mut changed = layout.apply(current, &ids);
        if matches!(focus, LayoutFocus::FollowHost)
            && let Some(slot) = entry.focused_index()
        {
            changed |= current.sync_focus(ids[slot], entry.focus.zoomed_block_id.is_some());
        }
        changed
    }

    fn attach_hosted_tab(
        &mut self,
        settings: &Settings,
        input: &mut InputState,
        entry: WindowView,
        focus: Option<BlockId>,
    ) -> Option<(usize, Option<PaneId>)> {
        let visible = self.catalog.project_window(&entry);
        let apply = visible.is_some();
        let entry = match visible {
            Some(Cow::Owned(projected)) => projected,
            _ => entry,
        };
        let selected = entry.focused_index();
        let zoomed = entry.focus.zoomed_block_id.is_some();
        let WindowView {
            id,
            layout: tab,
            session,
            ..
        } = entry;
        let layout = CheckedLayout::new(&tab)?;
        let members = self.members(&tab.blocks)?;

        let target = self.tabs.position(id).or_else(|| {
            self.tabs
                .iter()
                .position(|tab| tab.layout.is_empty() && self.catalog.tab(tab.id).is_none())
        });

        let target = match target {
            Some(index) => index,
            None if self.tabs.len() < MAX_LOCAL_TABS => {
                self.tabs.push(TabView::new(tab.name.clone()));
                self.tabs.len() - 1
            }
            None => return None,
        };

        let opened = &mut self.tabs[target];
        opened.name.clone_from(&tab.name);
        opened.id = id;
        opened.session = session;
        opened.automatic_name = tab.automatic_name;

        let ids = self.resolve_members(settings, members);
        for &id in &ids {
            if let Some(source) = self.tabs.containing(id)
                && source != target
            {
                input.cancel_pane_insert(id);
                self.tabs[source].layout.retain(|pane| pane != id);
            }
        }

        let current = &mut self.tabs[target].layout;
        if apply {
            layout.apply(current, &ids);
            if let Some(slot) = selected {
                current.sync_focus(ids[slot], zoomed);
            }
        } else {
            for &pane in &ids {
                if !current.contains(pane) {
                    current.add_pane(pane);
                }
            }
        }

        let preferred = tab
            .blocks
            .iter()
            .position(|&block| focus == Some(block))
            .map(|slot| ids[slot]);
        self.restore_host_tab_order();
        Some((self.tabs.position(id).expect("attached window"), preferred))
    }

    pub(super) fn register_host_tab(
        &mut self,
        entry: &WindowView,
        PaneBinding { pane: id, process }: PaneBinding,
    ) {
        let bound = self.catalog.tab(entry.id).is_none() && self.bind_host_tab(entry);
        let belongs = self
            .tabs
            .containing(id)
            .is_some_and(|index| self.tabs[index].id == entry.id)
            && entry.layout.blocks.contains(&process.block);
        let launched = belongs
            && self
                .panes
                .get_mut(&id)
                .is_some_and(|pane| pane.process.replace(process) != Some(process));
        if bound || launched {
            self.save();
        }
    }

    pub(crate) fn bind_host_tab(&mut self, entry: &WindowView) -> bool {
        let index = self.tabs.position(entry.id);
        let Some(index) = index else { return false };

        let tab = &mut self.tabs[index];
        let automatic = entry.layout.automatic_name;
        let rename = tab.name != entry.layout.name;
        let changed = tab.session != entry.session || tab.automatic_name != automatic;
        if rename {
            tab.name.clone_from(&entry.layout.name);
        }
        tab.session = entry.session;
        tab.automatic_name = automatic;
        rename || changed
    }

    fn members(&self, blocks: &[BlockId]) -> Option<Vec<Member>> {
        blocks
            .iter()
            .map(|&block| {
                let resource = self.catalog.block(block)?;
                if let Some(id) = self.attached_pane(resource.name) {
                    if self.panes[&id]
                        .process
                        .is_some_and(|process| process.block != block)
                    {
                        return None;
                    }
                    return Some(Member::Attached(id));
                }
                Some(Member::New {
                    name: resource.name.to_owned(),
                    title: resource.title.to_owned(),
                    process: resource.process,
                })
            })
            .collect()
    }

    fn resolve_members(&mut self, settings: &Settings, members: Vec<Member>) -> Vec<PaneId> {
        members
            .into_iter()
            .map(|member| match member {
                Member::Attached(id) => id,
                Member::New {
                    name,
                    title,
                    process,
                } => self.add_known_pane(settings, name, title, process),
            })
            .collect()
    }
}
