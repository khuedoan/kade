use super::MAX_LOCAL_TABS;
use crate::blocks::terminal::pane::Pane;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use kade_client::PaneId;
use kade_protocol::api::block::TerminalBinding;

use gpui::Context;
use kade_client::workspace::MoveTarget;
use kade_protocol::WindowId;
use kade_protocol::api::window::{LayoutEdit, MoveSplit, PanePlacement, SplitSide};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DropZones {
    Edges,
    EdgesAndCenter,
}

pub(crate) struct PaneMove {
    from: WindowId,
    pane: TerminalBinding,
    target: MoveTarget,
}

enum PaneEditor {
    File(DropZones),
    Host(WindowId),
}

impl Desktop {
    pub(crate) fn place_pane(
        &mut self,
        pane: PaneId,
        target: PaneId,
        placement: PanePlacement,
        cx: &mut Context<Self>,
    ) {
        match self.workspace.pane_editor(pane, target) {
            None => return,
            Some(PaneEditor::File(_)) => {
                if self.workspace.place_file_pane(pane, target, placement) {
                    self.focus_id(pane, cx);
                }
                return;
            }
            Some(PaneEditor::Host(id)) => {
                let (Some(source), Some(destination), Some(placement)) = (
                    self.workspace.panes[&pane].process,
                    self.workspace.panes[&target].process,
                    self.workspace.layout().placement(pane, target, placement),
                ) else {
                    return;
                };
                let edit = LayoutEdit::Place {
                    pane: source,
                    target: destination,
                    placement,
                };
                if !self.edit_layout(id, edit) {
                    return;
                }
            }
        }
        self.focus_id(pane, cx);
        self.workspace.save();
    }

    pub(crate) fn move_pane(&mut self, change: &PaneMove, cx: &Context<Self>) {
        self.overlay
            .dismiss_palette(&mut self.workspace, &mut self.input);
        match self.workspace.catalog.move_work(
            &self.workspace.host,
            change.from,
            &change.pane,
            change.target,
        ) {
            Ok(request) => {
                self.workspace.start(request);
            }
            Err(error) => self.open_tab_picker(Some(error.to_string()), cx),
        }
    }

    pub(crate) fn reconcile_tab_moves(&mut self, cx: &Context<Self>) -> bool {
        let previous_focus = self.workspace.layout().focused();
        let followed = if let Some(moved) = self.workspace.catalog.take_moved_pane() {
            self.workspace
                .follow_tab_scope(&mut self.input, moved.destination.session);
            self.open_shared_tab(moved.destination, Some(moved.process.block), cx);
            true
        } else {
            false
        };

        let moved = self.workspace.reconcile_pane_owners(&mut self.input);
        let (removed, active) = self.workspace.prune_unhosted_empty_tabs();
        if let Some(active) = active {
            self.activate_tab(active);
        }

        if !followed {
            self.workspace.reconcile_layout_focus(
                &mut self.input,
                &mut self.overlay,
                previous_focus,
            );
        }

        followed || removed || moved
    }
}

impl WorkspaceView {
    fn pane_editor(&self, pane: PaneId, target: PaneId) -> Option<PaneEditor> {
        if self.catalog.move_destination().is_some() || pane == target {
            return None;
        }

        let from = self.file_panes.anchor(pane);
        let to = self.file_panes.anchor(target);
        if from != pane || to != target {
            if !self.layout().contains(from) || !self.layout().contains(to) {
                return None;
            }
            if from == to {
                return Some(PaneEditor::File(DropZones::EdgesAndCenter));
            }
            return (from != pane).then_some(PaneEditor::File(DropZones::Edges));
        }

        if !self.can_move_pane(pane) || !self.can_move_pane(target) {
            return None;
        }

        Some(PaneEditor::Host(self.active_editor()?.id))
    }

    pub(crate) fn drop_zones(&self, pane: PaneId, target: PaneId) -> Option<DropZones> {
        let zones = match self.pane_editor(pane, target)? {
            PaneEditor::File(zones) => zones,
            PaneEditor::Host(_) if self.layout().can_swap(pane, target) => {
                DropZones::EdgesAndCenter
            }
            PaneEditor::Host(_) => DropZones::Edges,
        };

        Some(zones)
    }

    pub(crate) fn can_swap_panes(&self, pane: PaneId, target: PaneId) -> bool {
        self.drop_zones(pane, target) == Some(DropZones::EdgesAndCenter)
    }

    pub(crate) fn can_open_tab(&self, id: WindowId) -> bool {
        self.tabs.len() < MAX_LOCAL_TABS || self.tabs.position(id).is_some()
    }

    pub(crate) fn can_move_pane(&self, pane: PaneId) -> bool {
        self.panes.contains_key(&pane)
    }

    pub(crate) fn resolve_pane_move(&self, pane: PaneId, target: WindowId) -> Option<PaneMove> {
        let source = self.tabs.containing(pane)?;
        let tab = self.catalog.live_window(self.tabs[source].id)?;
        let pane = self.panes.get(&pane)?.binding()?;
        if self.catalog.move_destination().is_some()
            || tab.id == target
            || !self.can_open_tab(target)
            || self.catalog.tab(target)?.session != tab.session
        {
            return None;
        }

        let focused = self
            .tabs()
            .position(target)
            .and_then(|index| self.panes.get(&self.tabs[index].layout.focused()?));
        let anchor = match focused {
            Some(pane) => Some(
                self.catalog
                    .presented_process(&pane.resource, pane.process)?,
            ),
            None => None,
        };
        let target = MoveTarget::Tab(MoveSplit {
            id: target,
            anchor: anchor.map(Into::into),
            axis: self.tabs[source].layout.next_split_axis(),
            side: SplitSide::After,
            ratio: None,
        });
        Some(PaneMove {
            from: tab.id,
            pane,
            target,
        })
    }

    pub(crate) fn resolve_pane_detach(&self) -> Option<PaneMove> {
        let from = self.active_editor()?.id;
        let layout = self.layout();
        if self.catalog.move_destination().is_some() || !layout.has_splits() {
            return None;
        }

        let pane = self.panes.get(&layout.focused()?)?.binding()?;
        Some(PaneMove {
            from,
            pane,
            target: MoveTarget::NewTab,
        })
    }

    pub(crate) fn has_move_destination(&self) -> bool {
        if self.catalog.move_destination().is_some()
            || self
                .layout()
                .focused()
                .and_then(|id| self.panes.get(&id))
                .and_then(Pane::binding)
                .is_none()
        {
            return false;
        }

        self.active_editor().is_some_and(|source| {
            self.catalog.entries().any(|tab| {
                tab.id != source.id && source.session == tab.session && self.can_open_tab(tab.id)
            })
        })
    }
}
