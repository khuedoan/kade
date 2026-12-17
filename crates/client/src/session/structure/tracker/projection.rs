//! A relative edit starts from the last confirmed view. Never replay it on its own catalog echo.

use super::{Pending, Rejection, StructureEdit, StructureTracker};
use crate::session::structure::Focus;
use kade_protocol::WindowId;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::Catalog;
use kade_protocol::api::window::{FloatingPane, TiledLayout, WindowFocus, WindowView};

#[derive(Clone)]
pub(crate) struct Projection {
    members: Vec<TerminalBinding>,
    focus: WindowFocus,
    tree: TiledLayout,
    floating: Vec<FloatingPane>,
}

impl Projection {
    fn capture(tab: &WindowView, catalog: &Catalog) -> Option<Self> {
        let members = tab
            .layout
            .blocks
            .iter()
            .map(|&block| {
                let resource = catalog.terminal(block)?;
                Some(TerminalBinding {
                    name: resource.name.clone(),
                    process: resource.process(catalog.version.epoch),
                })
            })
            .collect::<Option<_>>()?;
        Some(Self {
            members,
            focus: tab.focus,
            tree: tab.layout.tree.clone(),
            floating: tab.layout.floating.clone(),
        })
    }

    pub(crate) fn view(&self, tab: &WindowView) -> WindowView {
        let mut visible = tab.clone();
        visible.focus = self.focus;
        visible.layout.tree.clone_from(&self.tree);
        visible.layout.floating.clone_from(&self.floating);
        visible
    }

    fn current(&self, tab: &WindowView, catalog: &Catalog) -> bool {
        self.members.len() == tab.layout.blocks.len()
            && self
                .members
                .iter()
                .zip(&tab.layout.blocks)
                .all(|(member, &block)| {
                    block == member.process.block
                        && catalog.terminal(block).is_some_and(|pane| {
                            pane.process(catalog.version.epoch) == member.process
                        })
                })
    }

    fn apply(&mut self, edit: &StructureEdit, catalog: &Catalog) -> Result<(), Rejection> {
        if let StructureEdit::Focus(focus) = *edit {
            let (Focus::Block(process) | Focus::Zoom(process)) = focus else {
                self.focus.is_active = true;
                return Ok(());
            };
            let block = process.block;
            let blocks = self
                .members
                .iter()
                .map(|m| m.process.block)
                .collect::<Vec<_>>();
            let focus = WindowFocus {
                is_active: true,
                focused_block_id: block,
                zoomed_block_id: matches!(focus, Focus::Zoom(_)).then_some(block),
            };
            if focus.visible(&blocks, &self.floating) != Some(block) {
                return Err(Rejection::TabChanged);
            }
            self.focus = focus;
            return Ok(());
        }
        let StructureEdit::Layout(edit) = edit else {
            return Err(Rejection::TabChanged);
        };
        edit.apply(
            &mut self.tree,
            &mut self.floating,
            catalog.split_policy,
            |target| {
                self.members
                    .iter()
                    .position(|member| target == &member.process)
                    .and_then(|position| u8::try_from(position).ok())
                    .ok_or(Rejection::TabChanged)
            },
        )
    }
}

impl Pending {
    fn projection(&self) -> Option<&Projection> {
        match self {
            Self::Sending { projected, .. } => projected.as_deref(),
            Self::AwaitingCatalog(saved) => saved.projected.as_deref(),
        }
    }

    pub(super) fn targets(&self) -> &[TerminalBinding] {
        self.projection().map_or(&[], |view| &view.members)
    }
}

impl StructureTracker {
    fn projected(&self, tab: &WindowView, catalog: &Catalog) -> Option<Projection> {
        let pending = self.pending.get(&tab.id)?;
        let projected = pending.projection()?;
        if !projected.current(tab, catalog) {
            return None;
        }
        let mut visible = projected.clone();
        if let Pending::Sending { queue, .. } = pending {
            for (_, edit) in queue {
                if !matches!(edit, StructureEdit::Layout(_) | StructureEdit::Focus(_)) {
                    return None;
                }
                if visible.apply(edit, catalog).is_err() {
                    break;
                }
            }
        }
        Some(visible)
    }

    pub(crate) fn visible(&self, tab: &WindowView, catalog: &Catalog) -> Option<WindowView> {
        Some(self.projected(tab, catalog)?.view(tab))
    }

    pub(crate) fn preview(
        &self,
        tab: Option<&WindowView>,
        catalog: &Catalog,
        edit: &StructureEdit,
    ) -> Result<Option<Box<Projection>>, Rejection> {
        let (Some(tab), StructureEdit::Layout(_) | StructureEdit::Focus(_)) = (tab, edit) else {
            return Ok(None);
        };
        let mut visible = self
            .projected(tab, catalog)
            .or_else(|| Projection::capture(tab, catalog))
            .ok_or(Rejection::TabChanged)?;
        visible.apply(edit, catalog)?;
        Ok(Some(Box::new(visible)))
    }

    pub(crate) fn set_preview(&mut self, id: WindowId, next: Option<Box<Projection>>) {
        if let Some(Pending::Sending { projected, .. }) = self.pending.get_mut(&id) {
            *projected = next;
        }
    }

    pub(crate) fn advance_preview(
        &mut self,
        tab: &WindowView,
        catalog: &Catalog,
        next: &StructureEdit,
    ) {
        if !matches!(next, StructureEdit::Layout(_) | StructureEdit::Focus(_)) {
            return;
        }
        let Some(Pending::Sending {
            confirmed,
            projected,
            ..
        }) = self.pending.get_mut(&tab.id)
        else {
            return;
        };
        let acknowledged = confirmed
            .as_ref()
            .filter(|saved| !catalog.version.observes(saved.receipt.version()))
            .and_then(|saved| saved.projected.as_deref())
            .filter(|saved| saved.current(tab, catalog));
        let Some(mut visible) = acknowledged
            .cloned()
            .or_else(|| Projection::capture(tab, catalog))
        else {
            return;
        };
        if visible.apply(next, catalog).is_ok() {
            *projected = Some(Box::new(visible));
        }
    }
}
