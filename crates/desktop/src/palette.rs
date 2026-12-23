pub(crate) mod commands;
mod input;
mod render;

use crate::actions;
use crate::actions::{
    Command, CommandSearch, DirectoryAction, FindStatus, NameEntry, Page, Palette, PaletteItems,
    PaneTarget, WindowPane,
};
use crate::blocks::Block;
use crate::hosts::saved::{self, SavedPage};
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabView, WorkspaceView};
use gpui::{App, Context, Window};
use kade_client::PaneId;
use kade_client::session::structure::Rejection;
use kade_client::workspace::SessionSave;
use kade_config::commands::{Builtin, Origin};
use kade_protocol::SessionId;
use kade_protocol::api::window::SplitDirection;
use kade_protocol::names::{valid_pane_label, valid_tab_name};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum LabelMatch {
    Exact,
    Prefix,
    WordStarts,
    Contains,
    OtherField,
}

impl Overlay {
    pub(crate) fn open_find(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        pane: PaneId,
    ) {
        self.open_palette(
            workspace,
            input,
            Palette::new(Page::FindText {
                pane,
                status: FindStatus::Idle,
            }),
        );
    }

    pub(crate) fn find_palette(&self) -> Option<&Palette> {
        self.palette
            .as_ref()
            .filter(|palette| matches!(palette.page, Page::FindText { .. }))
    }

    pub(crate) fn sidebar_filter_palette(&self) -> Option<&Palette> {
        self.palette
            .as_ref()
            .filter(|palette| matches!(palette.page, Page::SidebarFilter))
    }

    pub(crate) fn finish_sidebar_filter(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        cx: &mut Context<Desktop>,
    ) {
        if self.sidebar_filter_palette().is_some() {
            self.dismiss_palette(workspace, input);
            cx.notify();
        }
    }

    pub(crate) fn open_palette(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        next: Palette,
    ) {
        input.cancel_startup_input();
        workspace.cancel_session_save();
        input.keyboard.closing = None;
        self.dismiss_palette(workspace, input);
        self.palette = Some(next);
    }

    pub(crate) const fn accept_palette(&mut self) -> Option<Palette> {
        self.palette.take()
    }

    pub(crate) fn dismiss_palette(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
    ) {
        if let Some(Palette {
            page: Page::FindText { pane, .. },
            ..
        }) = self.accept_palette()
        {
            input.cancel_copy_find();
            if let Some(owner) = workspace.screen_mut(pane) {
                owner.finish_find();
            }
        }
    }
}
