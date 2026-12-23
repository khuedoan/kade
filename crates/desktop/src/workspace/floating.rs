use crate::layout::{self, Tile};
use crate::window::{Desktop, titlebar};
use gpui::prelude::*;
use kade_client::PaneId;
use kade_protocol::api::window::{FloatingEdit, LayoutEdit};

impl Desktop {
    fn edit_floating(&mut self, index: usize, edit: &FloatingEdit<PaneId>) -> bool {
        let Some(tab) = self
            .workspace
            .catalog()
            .live_window(self.workspace.tabs[index].id)
        else {
            return false;
        };
        let id = tab.id;
        let Ok(edit) = edit.try_map(|pane| {
            self.workspace
                .panes
                .get(pane)
                .and_then(|pane| pane.process)
                .ok_or(())
        }) else {
            return false;
        };
        self.edit_layout(id, LayoutEdit::Float(edit))
    }

    pub(crate) fn raise_floating_pane(&mut self, index: usize, pane: PaneId) -> bool {
        !self.workspace.tabs[index].layout.can_raise_float(pane)
            || self.edit_floating(index, &FloatingEdit::Raise { pane })
    }
}
