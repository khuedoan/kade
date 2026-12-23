//! Presentation settings stored with the confirmed workspace.

use crate::actions::TabMark;
use crate::connection::Host;
use crate::hosts::HostViewId;
use kade_client::hub::checkpoint::{self, Checkpoint, CheckpointWriter, TabState};
use kade_protocol::api::window::WindowView;
use kade_protocol::{SessionId, WindowId};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct HostViews {
    pub(crate) selected: Cell<Option<HostViewId>>,
    pub(crate) writer: Option<CheckpointWriter<ViewPreferences>>,
    pub(crate) marks: HostMarks,
}

#[derive(Default)]
pub(crate) struct HostMarks {
    by_tab: RefCell<BTreeMap<WindowId, TabMarks>>,
    changed: Cell<bool>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TabMarks {
    pub(crate) muted: bool,
    pub(crate) unread: bool,
}

impl HostViews {
    pub(crate) fn new(view: HostViewId) -> Self {
        Self {
            selected: Cell::new(Some(view)),
            ..Self::default()
        }
    }

    pub(crate) fn open(
        host: &Host,
        view: HostViewId,
    ) -> (Rc<Self>, Option<Checkpoint<ViewPreferences>>) {
        let (saved, writer) = kade_paths::desktop()
            .map_err(kade_client::Error::from)
            .and_then(|dir| checkpoint::open(host, &dir))
            .unwrap_or_else(|_| {
                tracing::warn!("Cannot restore desktop snapshot");
                (None, None)
            });
        (
            Rc::new(Self {
                writer,
                ..Self::new(view)
            }),
            saved,
        )
    }
}

impl HostMarks {
    pub(crate) fn get(&self, id: WindowId) -> TabMarks {
        self.by_tab.borrow().get(&id).copied().unwrap_or_default()
    }

    pub(crate) fn restore(&self, tab: &TabState) {
        self.set(
            tab.id,
            TabMarks {
                muted: tab.muted,
                unread: tab.unread,
            },
        );
    }

    pub(crate) fn apply(&self, id: WindowId, mark: TabMark) {
        let before = self.get(id);
        let mut flags = before;
        mark.apply(&mut flags);
        if flags != before {
            self.set(id, flags);
            self.changed.set(true);
        }
    }

    pub(crate) fn take_changed(&self) -> bool {
        self.changed.take()
    }

    fn set(&self, id: WindowId, flags: TabMarks) {
        let mut marks = self.by_tab.borrow_mut();
        if flags == TabMarks::default() {
            marks.remove(&id);
        } else {
            marks.insert(id, flags);
        }
    }

    pub(crate) fn retain_tabs(&self, tabs: &[WindowView]) {
        self.by_tab
            .borrow_mut()
            .retain(|id, _| tabs.iter().any(|tab| tab.id == *id));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PanePreferences {
    pub(crate) collapsed_pane_headers: bool,
    pub(crate) compact: bool,
    pub(crate) dim_unfocused: bool,
}

impl Default for PanePreferences {
    fn default() -> Self {
        Self {
            collapsed_pane_headers: true,
            compact: false,
            dim_unfocused: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ViewPreferences {
    pub(crate) sidebar_open: bool,
    pub(crate) sidebar_width: Option<i32>,
    pub(crate) sidebar_host_collapsed: bool,
    pub(crate) sidebar_collapsed_sessions: BTreeSet<SessionId>,

    pub(crate) panes: PanePreferences,
    pub(crate) program_notifications: bool,
    pub(crate) session_scope: Option<SessionId>,
}

impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            sidebar_width: None,
            sidebar_host_collapsed: false,
            sidebar_collapsed_sessions: BTreeSet::new(),

            panes: PanePreferences::default(),
            program_notifications: false,
            session_scope: None,
        }
    }
}
