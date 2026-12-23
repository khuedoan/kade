use crate::hosts::HostViewId;
pub(crate) mod drag;
pub(crate) mod grid;
pub(crate) mod movement;
pub(crate) mod split_resize;
mod tab_edits;

pub(crate) use self::tab_edits::TabEdit;
use self::tab_edits::TabEdits;
use crate::actions::TabMark;
use crate::activity::HostActivity;
use crate::blocks::terminal::Emulator;
use crate::components::chrome;
use crate::connection;
use crate::connection::Host;
use crate::layout::Layout;
use crate::resume::{HostViews, TabMarks, ViewPreferences};
#[cfg(feature = "scene")]
use crate::scene::Services;
use crate::session::Event;
use crate::settings::Settings;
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
