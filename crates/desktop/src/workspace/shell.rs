use super::grid::{CursorBlink, ScrollBar};
use crate::resume::{TabMarks, ViewPreferences};
use crate::workspace::{View, WorkspaceView};
use kade_client::hub::checkpoint::{Checkpoint, TabState};
use std::collections::BTreeSet;

impl WorkspaceView {
    fn tab_states(&self) -> impl Iterator<Item = TabState> {
        let loaded: BTreeSet<_> = self.tabs.iter().map(|tab| tab.id).collect();
        self.displayed_tabs().filter_map(move |tab| {
            let id = tab.id;
            let TabMarks { muted, unread } = self.marks(id);
            (muted || unread || loaded.contains(&id)).then_some(TabState { id, muted, unread })
        })
    }

    pub(crate) fn save(&self) {
        if self.is_selected_view()
            && let Some(writer) = &self.shared.writer
        {
            writer.save(
                &self.catalog,
                self.tab_states(),
                self.tabs.current().id,
                self.preferences.clone(),
            );
        }
    }
}
