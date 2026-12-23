mod devices;
mod scanner;

use super::{Machines, RemoteConnections, saved};
use crate::actions::{ConnectionEntry, HostAction, HostTask, Page, Palette};
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::window::{self, Desktop};
use crate::workspace::WorkspaceView;
use gpui::Context;

pub(crate) fn switch_tab(app: &mut Desktop, cx: &Context<Desktop>) {
    let Some(palette) = app.overlay.palette.as_ref().filter(|p| p.can_switch()) else {
        return;
    };
    match palette.page {
        Page::Connect(ConnectionEntry::Invite) => {
            app.overlay
                .run_connect_palette(&mut app.workspace, &mut app.input, None);
        }
        Page::Connect(ConnectionEntry::Ssh) => {
            app.overlay.open_palette(
                &mut app.workspace,
                &mut app.input,
                Palette::new(Page::Connect(ConnectionEntry::Invite)),
            );
        }
        Page::Hosts(HostAction::Open, _) if app.workspace.can_manage_devices() => {
            app.paired_devices(None, cx);
        }
        Page::Devices(_) => {
            saved::show(app, saved::SavedPage::Picker(HostAction::Open), cx);
        }
        _ => (),
    }
}

impl Machines {
    pub(crate) fn can_submit_host_address(&self, palette: &Palette) -> bool {
        palette
            .connect_request()
            .is_some_and(|source| self.access.refusal(&source).is_none())
    }
}

impl Overlay {
    pub(crate) fn run_connect_palette(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        notice: Option<String>,
    ) {
        self.open_palette(
            workspace,
            input,
            Palette {
                page: Page::Connect(ConnectionEntry::Ssh),
                notice,
                ..Default::default()
            },
        );
    }
}
