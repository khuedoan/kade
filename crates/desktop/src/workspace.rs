use crate::hosts::HostViewId;
mod catalog;
mod demand;
mod directory;
pub(crate) mod drag;
pub(crate) mod file_panes;
mod file_sync;
mod floating;
pub(crate) mod focus_history;
pub(crate) mod grid;
mod host_binding;
mod hosted_tabs;
pub(crate) mod movement;
mod preferences;
mod quick_terminal;
mod sessions;
mod shell;
pub(crate) mod split_resize;
mod structure_edits;
mod tab_edits;
mod tab_ownership;
mod terminal_events;
mod terminal_input;
mod undo;

use self::file_panes::{FilePane, Target};
use self::quick_terminal::QuickTerminal;
pub(crate) use self::tab_edits::TabEdit;
use self::tab_edits::TabEdits;
pub(crate) use self::undo::UndoNotice;
use crate::actions::TabMark;
use crate::activity::HostActivity;
use crate::blocks::Block;
use crate::blocks::terminal::Emulator;
use crate::blocks::terminal::pane::Pane;
use crate::components::chrome;
use crate::connection;
use crate::connection::Host;
use crate::hosts::{Feed, Machines};
#[cfg(all(test, feature = "visual-tests"))]
use crate::layout::Divider;
use crate::layout::Layout;
use crate::resume::{HostViews, TabMarks, ViewPreferences};
#[cfg(feature = "scene")]
use crate::scene::Services;
use crate::session::Event;
use crate::settings::Settings;
use crate::window::Desktop;
use crate::workspace::sessions::OpeningSession;
use crate::workspace::undo::PendingUndo;
use gpui::{Context, Entity};
use kade_client::PaneId;
use kade_client::api::window_id;
use kade_client::workspace::Workspace;
#[cfg(all(test, feature = "visual-tests"))]
use kade_protocol::api::window::SplitRatio;
use kade_protocol::api::window::{MAX_HOSTED_WINDOWS, SplitAxis, WindowView};
use kade_protocol::names::next_tab_name;
use kade_protocol::terminal::Input;
use kade_protocol::{BlockId, SessionId, WindowId};
use std::collections::BTreeMap;
use std::ops::{Index, IndexMut};
use std::rc::Rc;
use std::slice::Iter;
use std::sync::Arc;

const MAX_LOCAL_TABS: usize = MAX_HOSTED_WINDOWS;

pub(crate) enum View {
    Window,
    OpeningTab(WindowId),
    #[cfg(feature = "scene")]
    Scene(Services),
}

impl View {
    pub(crate) const fn native_io(&self) -> bool {
        matches!(self, Self::Window | Self::OpeningTab(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Content<T, F> {
    Terminal(T),
    File(F),
}

struct Blocks<T, F> {
    terminals: BTreeMap<PaneId, T>,
    files: BTreeMap<PaneId, F>,
}

impl<T, F> Blocks<T, F> {
    fn insert(&mut self, id: PaneId, content: Content<T, F>) {
        assert!(
            !self.terminals.contains_key(&id) && !self.files.contains_key(&id),
            "duplicate block {id}"
        );
        match content {
            Content::Terminal(pane) => {
                self.terminals.insert(id, pane);
            }
            Content::File(file) => {
                self.files.insert(id, file);
            }
        }
    }

    fn close(&mut self, id: PaneId, layout: Option<&mut Layout>) -> Option<Content<T, F>> {
        let content = self
            .terminals
            .remove(&id)
            .map(Content::Terminal)
            .or_else(|| self.files.remove(&id).map(Content::File))?;
        if let Some(layout) = layout {
            layout.retain(|pane| pane != id);
            if layout.zoomed() && !layout.has_splits() {
                layout.toggle_zoom();
            }
        }
        Some(content)
    }

    const fn new() -> Self {
        Self {
            terminals: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }
}

/// The tabs and blocks of one machine, as shown in one window.
pub(crate) struct WorkspaceView {
    host: Host,
    host_name: Option<String>,
    catalog: Workspace,
    tabs: Tabs,
    tab_edits: TabEdits,
    blocks: Blocks<Pane, FilePane>,
    file_sync: file_sync::FileSync,
    undo: Option<PendingUndo>,
    opening_session: Option<OpeningSession>,
    pane_ids: kade_client::PaneIds,
    preferences: ViewPreferences,
    host_activity: Arc<HostActivity>,
    feed: Option<Entity<Feed>>,
    view_id: HostViewId,
    shared: Rc<HostViews>,
    reported_focus: Option<PaneId>,
    focus_on_input: Option<PaneId>,
    events: async_channel::Sender<Event>,
    view: View,
    quick_terminal: Option<QuickTerminal>,
}

impl WorkspaceView {
    pub(crate) fn new(
        (host, host_name): (Host, Option<String>),
        view: View,
        feed: Option<Entity<Feed>>,
        cx: &Context<Desktop>,
        events: async_channel::Sender<Event>,
    ) -> Self {
        let view_id = HostViewId::current(cx);
        let shared = feed
            .as_ref()
            .map_or_else(Rc::default, |feed| Rc::clone(&feed.read(cx).views));
        Self {
            view_id,
            host,
            host_name,
            catalog: Workspace::default(),
            tabs: Tabs::new(),
            tab_edits: TabEdits::default(),
            blocks: Blocks::new(),
            file_sync: file_sync::FileSync::default(),
            undo: None,
            opening_session: None,
            pane_ids: kade_client::PaneIds::new(),
            preferences: ViewPreferences::default(),
            host_activity: Arc::default(),
            feed,
            shared,
            reported_focus: None,
            focus_on_input: None,
            events,
            view,
            quick_terminal: None,
        }
    }

    pub(crate) fn send_terminal_focus(
        &mut self,
        settings: &Settings,
        machines: &Machines,
        cx: &Context<Desktop>,
    ) {
        let Some(focused) = self.focused_pane() else {
            self.report_terminal_focus(None);
            return;
        };

        if self.focus_on_input != Some(focused) && machines.active_host_window(cx) {
            self.wake_pane(settings, focused);
            if let Some(pane) = self.blocks.terminals.get_mut(&focused) {
                pane.send(Input::Focus);
            }

            self.report_terminal_focus(Some(focused));
        }
    }

    pub(crate) const fn view(&self) -> &View {
        &self.view
    }

    pub(crate) fn saves_checkpoints(&self) -> bool {
        self.shared.writer.is_some()
    }

    pub(crate) fn is_selected_view(&self) -> bool {
        self.shared.selected.get() == Some(self.view_id)
    }

    pub(crate) fn select_view(&self) {
        let selected = Some(self.view_id);
        if self.shared.selected.replace(selected) != selected {
            self.save();
        }
    }

    pub(crate) fn release_view(&self, next: HostViewId) {
        if self.is_selected_view() {
            self.shared.selected.set(Some(next));
        }
    }

    pub(crate) fn marks(&self, id: WindowId) -> TabMarks {
        self.shared.marks.get(id)
    }

    pub(crate) fn block_muted(&self, block: BlockId) -> bool {
        self.catalog
            .owner(block)
            .is_some_and(|tab| self.marks(tab.id).muted)
    }

    #[cfg(all(test, feature = "visual-tests"))]
    pub(crate) const fn reported_focus(&self) -> Option<PaneId> {
        self.reported_focus
    }

    pub(crate) fn host_display_name(&self) -> String {
        self.host_name
            .clone()
            .unwrap_or_else(|| connection::label(&self.host))
    }

    pub(crate) fn block(&self, id: PaneId) -> Block<'_> {
        self.blocks.terminals.get(&id).map_or_else(
            || Block::File(self.file_block(id).expect("layout refers to an open block")),
            |pane| Block::Terminal(pane, self.pane_label(pane)),
        )
    }

    pub(crate) const fn panes(&self) -> &BTreeMap<PaneId, Pane> {
        &self.blocks.terminals
    }

    pub(crate) fn screen(&self, id: PaneId) -> Option<&Emulator> {
        self.blocks.terminals.get(&id)?.screen()
    }

    pub(crate) fn screen_mut(&mut self, id: PaneId) -> Option<&mut Emulator> {
        self.blocks.terminals.get_mut(&id)?.screen_mut()
    }

    pub(crate) fn pane_automatic_label<'a>(&'a self, pane: &'a Pane) -> Option<&'a str> {
        pane.process
            .and_then(|process| self.catalog.visible_label(process))
            .or_else(|| pane.automatic_label())
    }

    pub(crate) fn pane_label<'a>(&'a self, pane: &'a Pane) -> &'a str {
        self.pane_automatic_label(pane).unwrap_or(&pane.title)
    }

    pub(crate) fn pane_icon(&self, pane: &Pane) -> &'static str {
        let program = pane.process.and_then(|process| {
            self.host_activity
                .presentation(&pane.resource, process)
                .program
        });
        chrome::program_icon(program, self.pane_label(pane))
    }

    /// A hidden pane has no screen, so its program title comes from the host.
    pub(crate) fn block_label(&self, id: PaneId) -> &str {
        let block = self.block(id);
        if let Block::Terminal(pane, _) = block
            && self.pane_automatic_label(pane).is_none()
            && let Some(process) = pane.process
            && let Some(title) = self
                .host_activity
                .presentation(&pane.resource, process)
                .title
        {
            return title;
        }
        block.label()
    }

    pub(crate) const fn catalog(&self) -> &Workspace {
        &self.catalog
    }

    pub(crate) const fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    pub(crate) fn layout(&self) -> &Layout {
        &self.tabs.current().layout
    }

    pub(crate) fn focused_pane(&self) -> Option<PaneId> {
        let Some(Target::Terminal(id)) = self.pane_target() else {
            return None;
        };
        (self.active_tab_in_scope() && self.blocks.terminals.contains_key(&id)).then_some(id)
    }

    fn layout_mut(&mut self) -> &mut Layout {
        let active = self.tabs.active();
        &mut self.tabs[active].layout
    }

    pub(crate) fn toggle_zoom(&mut self) {
        self.layout_mut().toggle_zoom();
    }

    pub(crate) fn prefer_split(&mut self, axis: SplitAxis) {
        self.layout_mut().prefer_split(axis);
        self.save();
    }

    pub(crate) const fn clear_pending_terminal_focus(&mut self) {
        self.focus_on_input = None;
    }

    pub(crate) fn focus_view_pane(&mut self, pane: PaneId) {
        if !self.layout().contains(pane) {
            return;
        }

        self.focus_on_input = None;
        self.layout_mut().focus_visible_pane(pane);
    }

    #[cfg(all(test, feature = "visual-tests"))]
    pub(crate) fn resize_local_divider(
        &mut self,
        divider: Divider,
        offset: i32,
    ) -> Option<SplitRatio> {
        self.layout_mut().resize_divider(divider, offset)
    }

    pub(crate) fn report_terminal_focus(&mut self, next: Option<PaneId>) {
        let next = next.filter(|&id| self.live_input(id));
        if self.reported_focus == next {
            return;
        }

        if let Some(id) = self.reported_focus
            && self.live_input(id)
            && let Some(pane) = self.blocks.terminals.get_mut(&id)
        {
            pane.report_focus(false);
        }

        self.reported_focus = next.filter(|id| {
            self.blocks
                .terminals
                .get_mut(id)
                .is_some_and(|pane| pane.report_focus(true))
        });
    }
}

pub(crate) struct TabView {
    pub(crate) id: WindowId,
    pub(crate) session: Option<SessionId>,

    pub(crate) name: String,
    pub(crate) automatic_name: bool,
    pub(crate) layout: Layout,
}

impl TabView {
    fn new(name: String) -> Self {
        Self {
            id: window_id(),
            session: None,
            name,
            automatic_name: true,
            layout: Layout::new(),
        }
    }
}

pub(crate) struct Tabs {
    tabs: Vec<TabView>,
    active: usize,
}

impl Tabs {
    fn new() -> Self {
        Self {
            tabs: vec![TabView::new("Main".into())],
            active: 0,
        }
    }

    pub(crate) const fn active(&self) -> usize {
        self.active
    }

    pub(crate) fn current(&self) -> &TabView {
        &self.tabs[self.active]
    }

    fn select(&mut self, index: usize) {
        assert!(
            index < self.len(),
            "Cannot select tab {index} in a workspace with {} tabs",
            self.len()
        );

        self.active = index;
    }

    pub(crate) const fn len(&self) -> usize {
        self.tabs.len()
    }

    pub(crate) fn iter(&self) -> Iter<'_, TabView> {
        self.tabs.iter()
    }

    pub(crate) fn get(&self, index: usize) -> Option<&TabView> {
        self.tabs.get(index)
    }

    fn push(&mut self, tab: TabView) {
        self.tabs.push(tab);
    }

    pub(crate) fn position(&self, id: WindowId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn default_tab_name(&self) -> String {
        next_tab_name(self.tabs.iter().map(|tab| tab.name.as_str()))
    }

    pub(crate) fn containing(&self, pane: PaneId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.layout.contains(pane))
    }

    fn remove_tab(&mut self, index: usize) -> Option<usize> {
        assert!(
            self.tabs.len() > 1,
            "replace the last tab before removing it"
        );

        let selected = index == self.active;
        self.tabs.remove(index);
        if selected {
            self.active = index.min(self.tabs.len() - 1);
        } else if index < self.active {
            self.active -= 1;
        }

        selected.then_some(self.active)
    }

    fn apply_host_order<'a>(
        &mut self,
        hosted: impl Iterator<Item = &'a WindowView> + Clone,
    ) -> bool {
        let mut slots: Vec<_> = hosted
            .clone()
            .filter_map(|tab| self.position(tab.id))
            .collect();
        if slots.is_sorted() {
            return false;
        }

        let active = self.current().id;
        slots.sort_unstable();
        let mut destinations = slots.into_iter();

        for tab in hosted {
            if let Some(source) = self.position(tab.id) {
                let destination = destinations.next().expect("one slot per hosted tab");
                self.tabs.swap(source, destination);
            }
        }

        self.active = self.position(active).expect("reorder preserves every tab");
        true
    }
}

impl Index<usize> for Tabs {
    type Output = TabView;

    fn index(&self, index: usize) -> &Self::Output {
        &self.tabs[index]
    }
}

impl IndexMut<usize> for Tabs {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self.tabs[index]
    }
}

impl TabMark {
    pub(crate) const fn choices(tab: TabMarks) -> [Self; 2] {
        [
            if tab.muted { Self::Unmute } else { Self::Mute },
            if tab.unread { Self::Read } else { Self::Unread },
        ]
    }

    pub(crate) const fn apply(self, tab: &mut TabMarks) {
        match self {
            Self::Mute => tab.muted = true,
            Self::Unmute => tab.muted = false,
            Self::Read => tab.unread = false,
            Self::Unread => tab.unread = true,
        }
    }
}

#[test]
fn menu_and_shortcuts_change_only_the_selected_tab_property() {
    for muted in [false, true] {
        for unread in [false, true] {
            let mut tab = TabMarks { muted, unread };
            let [muting, read_state] = TabMark::choices(tab);

            assert_ne!(muting.builtin(), read_state.builtin());

            muting.apply(&mut tab);
            assert_eq!(tab.muted, !muted);
            assert_eq!(tab.unread, unread);
            assert!(!TabMark::choices(tab).contains(&muting));

            read_state.apply(&mut tab);
            assert_eq!(tab.muted, !muted);
            assert_eq!(tab.unread, !unread);
            assert!(!TabMark::choices(tab).contains(&read_state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Blocks, Content, Layout};
    use crate::test_pane;
    use kade_protocol::api::window::{PanePlacement, SplitAxis, SplitPolicy};

    #[test]
    fn lean_block_layout() {
        for row in include_str!("../tests/fixtures/blocks.tsv").lines() {
            let [kinds, x, y, closed, opened, moved, remaining]: [&str; 7] =
                row.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let pane = |s: &str| test_pane(s.parse().unwrap());
            let mut blocks = Blocks::new();
            let mut layout = Layout::new();
            for (index, kind) in kinds.bytes().enumerate() {
                let id = test_pane(index + 1);
                let content = match kind {
                    b't' => Content::Terminal(kind),
                    b'f' => Content::File(kind),
                    _ => panic!("{row}"),
                };
                blocks.insert(id, content);
                let axis = if index == 2 {
                    SplitAxis::Vertical
                } else {
                    SplitAxis::Horizontal
                };
                layout.add_pane_along(id, axis);
            }
            let check = |layout: &Layout, blocks: &Blocks<u8, u8>, expected: &str| {
                let ids = layout.ordered_panes();
                let order: Vec<_> = ids.iter().map(|id| id.get()).collect();
                assert_eq!(format!("{order:?}"), expected, "{row}");
                assert_eq!(ids.len(), blocks.files.len() + blocks.terminals.len());
                for id in ids {
                    let kind = blocks.terminals.get(&id).or_else(|| blocks.files.get(&id));
                    assert_eq!(
                        kind,
                        kinds.as_bytes().get(usize::try_from(id.get()).unwrap() - 1)
                    );
                }
            };
            check(&layout, &blocks, opened);
            layout.place(
                pane(x),
                pane(y),
                PanePlacement::Left,
                SplitPolicy::AnchorOnly,
            );
            check(&layout, &blocks, moved);
            let id = pane(closed);
            blocks.close(id, Some(&mut layout)).unwrap();
            check(&layout, &blocks, remaining);
        }
    }
}
