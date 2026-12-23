pub(crate) mod close;
pub(crate) mod drag;
mod labels;
pub(crate) mod list;
pub(crate) mod overview;
mod selection;

use super::window::Desktop;
use crate::actions::{MenuTab, Page, Palette, TabMark};
use crate::components::feedback::ErrorDisplay;
use crate::hosts::WindowSpec;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabView, WorkspaceView};
use gpui::{Context, Pixels, Point};
use kade_client::PaneId;
use kade_protocol::api::window::WindowView;
use kade_protocol::{SessionId, WindowId};

#[derive(Clone, Copy)]
pub(crate) enum TabSelection {
    Attached(usize),
    Hosted(WindowId),
}

impl WorkspaceView {
    pub(crate) fn follow_tab_scope(&mut self, input: &mut InputState, session: Option<SessionId>) {
        if self.preferences().session_scope.is_some() {
            self.set_session_scope(input, session);
        }
    }

    pub(crate) fn host_tab(&self, index: usize) -> Option<&WindowView> {
        self.hosted_entry(self.tabs().get(index)?)
    }

    pub(crate) fn hosted_entry(&self, tab: &TabView) -> Option<&WindowView> {
        self.catalog().tab(tab.id)
    }
}
