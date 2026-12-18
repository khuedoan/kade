//! Own named sessions and ungrouped windows. Keep the global order across transfers.

use super::focus::History;
use super::store::{Edit, WriterState};
use super::window_registry::WindowDraft;
use super::{Sessions, Workspace};
use crate::{Error, Result};
use kade_protocol::api::block::PlacedPane;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::session::{SessionCloseGuard, SessionView};
use kade_protocol::api::window::{WindowLayout, WindowView};
use kade_session::{BlockId, SessionId, SessionScope, UndoOrder, WindowFocus, WindowId};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Default)]
pub(crate) struct SessionDirectory {
    named: Vec<NamedSession>,
    ungrouped: Arc<WindowGroup>,
    order: Vec<WindowId>,
    session_order: UndoOrder<SessionId>,
    window_order: UndoOrder<WindowId>,
}

#[derive(Clone)]
pub(crate) struct NamedSession {
    view: SessionView,
    group: Arc<WindowGroup>,
    opened_at: Option<u64>,
    members_changed_at: Option<u64>,
}

impl NamedSession {
    pub(crate) const fn view(&self) -> &SessionView {
        &self.view
    }

    pub(super) fn windows(&self) -> &[WindowView] {
        &self.group.windows
    }

    fn replace_group(&mut self, group: Arc<WindowGroup>) {
        if !Arc::ptr_eq(&self.group, &group) && !self.group.same_members(&group) {
            self.members_changed_at = None;
        }
        self.group = group;
    }

    pub(super) fn remove_block(&mut self, block: BlockId) {
        if self
            .windows()
            .iter()
            .any(|tab| tab.layout.blocks.contains(&block))
        {
            let group = Arc::make_mut(&mut self.group);
            group
                .windows
                .retain_mut(|tab| Workspace::remove_from_layout(tab, block));
        }
    }
}

#[derive(Clone, Default)]
struct WindowGroup {
    windows: Vec<WindowView>,
    history: History,
}

impl WindowGroup {
    fn new(mut windows: Vec<WindowView>, mut history: History) -> Self {
        history.reconcile(&mut windows);
        history.remember(&windows);
        Self { windows, history }
    }

    fn revise(
        &self,
        index: usize,
        change: impl FnOnce(&mut WindowLayout<BlockId>, &mut WindowFocus) -> Result<()>,
    ) -> Result<Option<Self>> {
        let mut windows = self.windows.clone();
        let window = &mut windows[index];
        change(&mut window.layout, &mut window.focus)?;
        if window.focus.is_active {
            let id = window.id;
            for other in &mut windows {
                other.focus.is_active = other.id == id;
            }
        }
        Ok((windows != self.windows).then(|| Self::new(windows, self.history.clone())))
    }

    fn same_members(&self, next: &Self) -> bool {
        if self.windows.len() != next.windows.len() {
            return false;
        }
        if self
            .windows
            .iter()
            .zip(&next.windows)
            .all(|(before, after)| {
                before.id == after.id && before.layout.blocks == after.layout.blocks
            })
        {
            return true;
        }

        let blocks: BTreeMap<_, _> = next
            .windows
            .iter()
            .map(|window| (window.id, &window.layout.blocks))
            .collect();
        self.windows.iter().all(|window| {
            blocks.get(&window.id).is_some_and(|other| {
                window.layout.blocks.len() == other.len()
                    && window
                        .layout
                        .blocks
                        .iter()
                        .all(|block| other.contains(block))
            })
        })
    }
}

impl SessionDirectory {
    pub(super) fn record_changes(&mut self, revision: u64) {
        for session in &mut self.named {
            session.opened_at.get_or_insert(revision);
            session.members_changed_at.get_or_insert(revision);
        }
    }

    pub(super) fn members_changed(&mut self, id: Option<SessionId>) {
        if let Some(id) = id
            && let Some(session) = self.named.iter_mut().find(|session| session.view.id == id)
        {
            session.members_changed_at = None;
        }
    }

    pub(super) fn can_close_session(
        &self,
        id: SessionId,
        guard: SessionCloseGuard,
        at: CatalogVersion,
    ) -> bool {
        self.session(id).is_some_and(|session| {
            let since = match guard {
                SessionCloseGuard::Membership => session.members_changed_at,
                SessionCloseGuard::Selection => session.opened_at,
            };
            since.is_some_and(|revision| revision <= at.revision)
        })
    }

    pub(super) fn from_saved(sessions: Vec<SessionView>, windows: Vec<WindowView>) -> Self {
        let mut directory = Self::default();
        for view in sessions {
            directory.add_session(view);
        }
        directory.replace_windows(windows);
        directory
    }

    pub(super) fn sessions(&self) -> impl ExactSizeIterator<Item = &SessionView> {
        self.named.iter().map(NamedSession::view)
    }

    pub(crate) fn session(&self, id: SessionId) -> Option<&NamedSession> {
        self.named.iter().find(|session| session.view.id == id)
    }

    pub(super) fn add_session(&mut self, view: SessionView) {
        self.named.push(NamedSession {
            view,
            group: Arc::default(),
            opened_at: None,
            members_changed_at: None,
        });
    }

    pub(super) fn rename_session(&mut self, id: SessionId, name: String) -> Result<SessionView> {
        let index = self.session_index(id)?;
        if !SessionView::valid_name(&name) {
            return Err(Error::Invalid("session name"));
        }
        self.named[index].view.name = name;
        Ok(self.named[index].view.clone())
    }

    pub(super) fn order_session(
        &mut self,
        id: SessionId,
        before: Option<SessionId>,
    ) -> Result<bool> {
        if before == Some(id) {
            return Err(Error::Unsupported("Cannot move a session before itself"));
        }

        let previous = self.session_index(id)?;
        let target = before
            .map(|id| self.session_index(id))
            .transpose()?
            .unwrap_or(self.named.len());
        let next = target - usize::from(previous < target);
        if previous == next {
            return Ok(false);
        }
        let session = self.named.remove(previous);
        self.named.insert(next, session);
        Ok(true)
    }

    pub(super) fn remove_session(&mut self, id: SessionId) -> Result<NamedSession> {
        let index = self.session_index(id)?;
        let session = self.named.remove(index);
        self.order
            .retain(|id| !session.windows().iter().any(|window| window.id == *id));
        Ok(session)
    }

    pub(super) fn restore_session(&mut self, mut session: NamedSession, windows: Vec<WindowView>) {
        let index = self
            .session_order
            .index(session.view.id, self.named.iter().map(|s| s.view.id));
        session.group = Arc::default();
        session.opened_at = None;
        session.members_changed_at = None;
        self.named.insert(index, session);
        self.replace_windows(windows);
    }

    fn session_index(&self, id: SessionId) -> Result<usize> {
        self.named
            .iter()
            .position(|session| session.view.id == id)
            .ok_or(Error::Missing("session"))
    }

    pub(super) fn remember_order(
        &mut self,
        closed_sessions: impl Iterator<Item = SessionId>,
        closed_windows: impl Iterator<Item = WindowId>,
    ) {
        self.session_order
            .remember(self.named.iter().map(|s| s.view.id), closed_sessions);
        self.window_order
            .remember(self.order.iter().copied(), closed_windows);
    }

    pub(super) fn restore_window_index(&self, id: WindowId, windows: &[WindowView]) -> usize {
        self.window_order
            .index(id, windows.iter().map(|window| window.id))
    }

    pub(super) const fn window_count(&self) -> usize {
        self.order.len()
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.named.is_empty() && self.order.is_empty()
    }

    pub(crate) fn windows(&self) -> impl ExactSizeIterator<Item = &WindowView> + Clone {
        self.order
            .iter()
            .map(|&id| self.window(id).expect("window in global order"))
    }

    pub(crate) fn catalog_windows(&self) -> impl Iterator<Item = &WindowView> {
        self.named
            .iter()
            .flat_map(NamedSession::windows)
            .chain(&self.ungrouped.windows)
    }

    pub(super) fn scope_windows(&self, scope: SessionScope) -> Option<&[WindowView]> {
        self.group(scope).map(|group| group.windows.as_slice())
    }

    pub(super) fn window(&self, id: WindowId) -> Option<&WindowView> {
        self.locate(id)
            .map(|(_, group, index)| &group.windows[index])
    }

    pub(super) fn window_index(&self, id: WindowId) -> Option<usize> {
        self.order.iter().position(|&window| window == id)
    }

    pub(super) fn to_vec(&self) -> Vec<WindowView> {
        self.windows().cloned().collect()
    }

    fn locate(&self, id: WindowId) -> Option<(SessionScope, &WindowGroup, usize)> {
        self.groups().find_map(|(scope, group)| {
            let index = group.windows.iter().position(|window| window.id == id)?;
            Some((scope, group, index))
        })
    }

    fn groups(&self) -> impl Iterator<Item = (SessionScope, &WindowGroup)> {
        self.named
            .iter()
            .map(|session| (SessionScope::Named(session.view.id), session.group.as_ref()))
            .chain([(SessionScope::Ungrouped, self.ungrouped.as_ref())])
    }

    fn group(&self, scope: SessionScope) -> Option<&WindowGroup> {
        match scope {
            SessionScope::Named(id) => self.session(id).map(|session| session.group.as_ref()),
            SessionScope::Ungrouped => Some(&self.ungrouped),
        }
    }

    pub(super) fn replace_windows(&mut self, windows: Vec<WindowView>) {
        let mut grouped = BTreeMap::<SessionScope, Vec<WindowView>>::new();
        let mut order = Vec::with_capacity(windows.len());
        for window in windows {
            order.push(window.id);
            grouped
                .entry(window.session.into())
                .or_default()
                .push(window);
        }

        let mut revised =
            |scope, group| self.revise_group(group, grouped.remove(&scope).unwrap_or_default());
        let ungrouped = revised(SessionScope::Ungrouped, &self.ungrouped);
        let named: Vec<_> = self
            .named
            .iter()
            .map(|session| revised(SessionScope::Named(session.view.id), &session.group))
            .collect();
        assert!(grouped.is_empty(), "windows belong to known sessions");

        for (session, group) in self.named.iter_mut().zip(named) {
            session.replace_group(group);
        }
        self.ungrouped = ungrouped;
        self.order = order;
    }

    fn revise_group(
        &self,
        previous: &Arc<WindowGroup>,
        windows: Vec<WindowView>,
    ) -> Arc<WindowGroup> {
        if windows == previous.windows {
            return Arc::clone(previous);
        }
        if windows.is_empty() {
            return Arc::default();
        }

        let mut history = previous.history.clone();
        for window in &windows {
            if let Some((scope, origin, _)) = self.locate(window.id)
                && scope.id() != window.session
            {
                history.adopt(window.id, &origin.history);
            }
        }
        Arc::new(WindowGroup::new(windows, history))
    }

    pub(super) fn active(
        &self,
        windows: &[WindowView],
        session: Option<SessionId>,
    ) -> Option<WindowId> {
        let entries = windows.iter().filter(|entry| entry.session == session);
        self.group(session.into()).map_or_else(
            || entries.clone().next().map(|entry| entry.id),
            |group| group.history.active(entries.clone()),
        )
    }

    pub(super) fn reconcile_visible(&self, windows: &mut [WindowView]) {
        for (scope, group) in self.groups() {
            let active = group
                .history
                .active(windows.iter().filter(|entry| entry.session == scope.id()));
            for window in windows
                .iter_mut()
                .filter(|entry| entry.session == scope.id())
            {
                group.history.reconcile_window(window, active);
            }
        }
    }
}

pub(super) enum WindowChange {
    Layout,
    Exchanged(PlacedPane, PlacedPane),
    Renamed(WindowId),
    Added(WindowId),
    Removed(WindowId),
}

pub(super) struct WindowRevision {
    scope: SessionScope,
    group: WindowGroup,
    change: WindowChange,
}

impl WindowRevision {
    pub(super) fn apply(self, state: &mut Workspace) -> Result<()> {
        let group = Arc::new(self.group);
        match self.scope {
            SessionScope::Named(id) => {
                let index = state.directory.session_index(id)?;
                state.directory.named[index].replace_group(group);
            }
            SessionScope::Ungrouped => state.directory.ungrouped = group,
        }
        match self.change {
            WindowChange::Layout => {}
            WindowChange::Exchanged(first, second) => {
                state.replace_held_neighbor(
                    first.window,
                    first.process.block,
                    second.process.block,
                );
                state.replace_held_neighbor(
                    second.window,
                    second.process.block,
                    first.process.block,
                );
            }
            WindowChange::Renamed(id) => state.rename_held_panes(id),
            WindowChange::Added(id) => state.directory.order.push(id),
            WindowChange::Removed(id) => state.directory.order.retain(|&other| other != id),
        }
        Ok(())
    }
}

impl Sessions {
    pub(super) fn edit_window(
        &self,
        id: WindowId,
        change: impl FnOnce(
            &Workspace,
            SessionScope,
            &mut WindowLayout<BlockId>,
            &mut WindowFocus,
        ) -> Result<()>,
    ) -> Result<CatalogVersion> {
        let committed = self.transact(|edit, _| edit.edit_window(id, change))?;
        Ok(committed.version)
    }
}

impl Edit {
    pub(super) fn edit_placement(
        &mut self,
        scope: SessionScope,
        writer: &WriterState,
        change: impl FnOnce(&mut WindowDraft<'_>) -> Result<WindowChange>,
    ) -> Result<()> {
        let state = self.state();
        let group = state
            .directory
            .group(scope)
            .ok_or(Error::Missing("session"))?;
        let mut draft = WindowDraft {
            state,
            writer,
            entries: group.windows.clone(),
        };
        let change = change(&mut draft)?;
        if draft.entries == group.windows {
            return Ok(());
        }
        self.revise_window(WindowRevision {
            scope,
            group: WindowGroup::new(draft.entries, group.history.clone()),
            change,
        })
    }

    pub(super) fn edit_window(
        &mut self,
        id: WindowId,
        change: impl FnOnce(
            &Workspace,
            SessionScope,
            &mut WindowLayout<BlockId>,
            &mut WindowFocus,
        ) -> Result<()>,
    ) -> Result<()> {
        let state = self.state();
        let (scope, group, index) = state.directory.locate(id).ok_or(Error::Missing("window"))?;
        let Some(next) =
            group.revise(index, |layout, focus| change(state, scope, layout, focus))?
        else {
            return Ok(());
        };
        let old = &group.windows[index].layout;
        let new = &next.windows[index].layout;
        let renamed = old.name != new.name || old.automatic_name != new.automatic_name;
        self.revise_window(WindowRevision {
            scope,
            group: next,
            change: if renamed {
                WindowChange::Renamed(id)
            } else {
                WindowChange::Layout
            },
        })
    }
}
