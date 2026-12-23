use crate::hosts::HostViewId;
pub(crate) mod drag;
pub(crate) mod file_panes;
pub(crate) mod focus_history;
pub(crate) mod grid;
mod host_binding;
mod hosted_tabs;
pub(crate) mod movement;
mod quick_terminal;
mod sessions;
pub(crate) mod split_resize;
mod structure_edits;
mod tab_edits;
mod tab_ownership;
mod terminal_input;
mod undo;

use self::file_panes::{FilePanes, Target};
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

/// The tabs and blocks of one machine, as shown in one window.
pub(crate) struct WorkspaceView {
    host: Host,
    host_name: Option<String>,
    catalog: Workspace,
    tabs: Tabs,
    tab_edits: TabEdits,
    panes: BTreeMap<PaneId, Pane>,
    file_panes: FilePanes,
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
    pub(crate) const fn catalog(&self) -> &Workspace {
        &self.catalog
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
