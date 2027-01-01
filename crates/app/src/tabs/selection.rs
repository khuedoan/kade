//! Resolve UI selections again at dispatch, since the catalog may change while a menu is open.

use crate::actions::{OtherTabs, Page, Palette, SessionTabs};
use crate::components::feedback::Feedback;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabEdit, WorkspaceView};
use kade_client::workspace::TabPosition;
use kade_protocol::WindowId;
#[cfg(feature = "scene")]
use kade_protocol::api::window::WindowLayout;
use kade_protocol::api::window::WindowView;

impl WorkspaceView {
    pub(crate) fn move_target(&self, id: WindowId, step: isize) -> Option<TabPosition> {
        let current = self.catalog().live_window(id)?;
        let mut tabs = self
            .displayed_tabs()
            .filter(|tab| tab.session == current.session);
        let index = tabs.clone().position(|tab| tab.id == current.id)?;
        let target = tabs.nth(index.checked_add_signed(step)?)?.id;
        Some(if step > 0 {
            TabPosition::After(target)
        } else {
            TabPosition::Before(target)
        })
    }

    pub(super) fn drop_tabs(
        &mut self,
        feedback: &mut Feedback,
        selection: &[WindowId],
        from: WindowId,
        to: WindowId,
    ) {
        let first = self
            .displayed_tabs()
            .find(|tab| tab.id == from || tab.id == to);
        let position = if first.is_some_and(|tab| tab.id == from) {
            TabPosition::After(to)
        } else {
            TabPosition::Before(to)
        };
        self.move_selection(feedback, selection, position);
    }

    pub(crate) fn move_selection(
        &mut self,
        feedback: &mut Feedback,
        selection: &[WindowId],
        position: TabPosition,
    ) {
        let (TabPosition::Before(target) | TabPosition::After(target)) = position;
        let Some(to) = self.reorder_target(selection, target) else {
            return;
        };
        self.edit_tab(
            feedback,
            TabEdit::Move {
                session: to.session,
                selection: selection.to_vec(),
                position,
            },
        );
    }

    pub(crate) fn can_close_tab(&self, id: WindowId) -> bool {
        self.catalog()
            .live_window(id)
            .is_some_and(|tab| !tab.layout.blocks.is_empty())
    }

    pub(crate) fn sibling_tabs(&self, side: OtherTabs) -> impl Iterator<Item = WindowId> {
        let session = self.current_tab_session();
        let tabs = self.listed_ids(session);
        let active = tabs.clone().position(|id| id == self.tabs().current().id);
        tabs.enumerate().filter_map(move |(index, id)| {
            (side.includes(index.cmp(&active?))
                && self.catalog().live_window(id)?.session == session)
                .then_some(id)
        })
    }

    #[cfg(feature = "scene")]
    pub(crate) fn shared_layout(&self, index: usize) -> WindowLayout<String> {
        let workspace = &self.tabs()[index];
        let ids: Vec<_> = workspace
            .layout
            .pane_ids()
            .into_iter()
            .filter(|id| self.panes().contains_key(id))
            .collect();
        WindowLayout {
            name: workspace.name.clone(),
            automatic_name: workspace.automatic_name,
            blocks: ids
                .iter()
                .map(|id| self.panes()[id].resource.clone())
                .collect(),
            tree: workspace.layout.share(&ids).expect("valid scene layout"),
            floating: workspace.layout.share_floating(&ids),
        }
    }

    pub(super) fn reorder_target(
        &self,
        keys: &[WindowId],
        target: WindowId,
    ) -> Option<&WindowView> {
        let destination = self.catalog().live_window(target)?;
        let in_scope = self
            .preferences()
            .session_scope
            .is_none_or(|id| destination.session == Some(id));
        (in_scope
            && !keys.is_empty()
            && keys.iter().all(|&key| {
                key != target
                    && self
                        .catalog()
                        .live_window(key)
                        .is_some_and(|tab| tab.session == destination.session)
            }))
        .then_some(destination)
    }

    pub(crate) fn can_assign_session(&self, tabs: &SessionTabs) -> bool {
        self.session_selection(tabs).is_some()
    }

    pub(crate) fn session_selection(&self, tabs: &SessionTabs) -> Option<Vec<WindowId>> {
        match tabs {
            SessionTabs::Active(id) => (self.movable_session_tab() == Some(*id)).then(|| vec![*id]),
            SessionTabs::Marked(keys) => {
                if !self.catalog().can_group_sessions() || keys.is_empty() {
                    return None;
                }

                keys.iter()
                    .all(|&key| self.catalog().live_window(key).is_some())
                    .then(|| keys.clone())
            }
        }
    }
}

impl Overlay {
    pub(super) fn open_selection_sessions(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        marked: Vec<WindowId>,
    ) {
        let tabs = SessionTabs::Marked(marked);
        if workspace.can_assign_session(&tabs) {
            self.tab_overview = None;
            self.open_palette(workspace, input, Palette::new(Page::TabSession(tabs)));
        }
    }
}
