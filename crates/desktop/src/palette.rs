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

impl Desktop {
    pub(crate) fn open_pane_picker(&mut self, cx: &Context<Self>) {
        let palette = Palette {
            page: Page::Panes {
                other: self.other_host_panes(cx),
            },
            target: self
                .workspace
                .focused_display_pane()
                .map(|id| Command::FocusPane(PaneTarget::Attached(id))),
            ..Default::default()
        };
        self.overlay
            .open_palette(&mut self.workspace, &mut self.input, palette);
    }

    pub(crate) fn toggle_palette(&mut self, cx: &mut Context<Self>) {
        self.input.shortcuts.clear();

        if self
            .overlay
            .palette
            .as_ref()
            .is_some_and(|palette| palette.anchor().is_none())
        {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        } else {
            let search = CommandSearch {
                tab_hosts: self.other_tab_hosts(cx),
                panes: self.other_host_panes(cx),
                sessions: self.session_search(cx),
                ..Default::default()
            };
            saved::show(self, SavedPage::Commands(search), cx);
        }

        cx.notify();
    }

    fn other_host_panes(&self, cx: &Context<Self>) -> Vec<WindowPane> {
        let mut panes = Vec::new();

        for (host, app) in self.other_hosts(cx) {
            let label = app.workspace.host_display_name();

            for tab in app.workspace.tabs().iter() {
                for (index, id) in app
                    .workspace
                    .file_panes()
                    .expand(&tab.layout)
                    .pane_ids()
                    .into_iter()
                    .enumerate()
                {
                    panes.push(WindowPane {
                        target: PaneTarget::View { host, pane: id },
                        label: app.workspace.block_label(id).to_owned(),
                        detail: format!("{label} · {} · Pane {}", tab.name, index + 1),
                    });
                }
            }

            panes.extend(app.workspace.unattached_panes().map(|pane| {
                let display = app
                    .workspace
                    .host_activity()
                    .presentation(pane.name, pane.process);
                WindowPane {
                    target: PaneTarget::Activity {
                        host,
                        address: pane.process,
                    },
                    label: pane.display_label(display).to_owned(),
                    detail: format!("{label} · {}", pane.title),
                }
            }));
        }

        panes
    }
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
