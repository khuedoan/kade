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

pub(crate) struct Tabs {
    tabs: Vec<TabView>,
    active: usize,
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
