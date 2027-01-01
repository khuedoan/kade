mod devices;
mod scanner;

use super::{Machines, RemoteConnections, saved};
use crate::actions::{ConnectionEntry, HostAction, HostTask, Page, Palette};
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::window::{self, Desktop};
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::connection::ConnectHost;
use std::mem;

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
    pub(crate) fn submit_host_address(&mut self, workspace: &WorkspaceView, cx: &Context<Desktop>) {
        if let Some(source) = self.palette.as_ref().and_then(Palette::connect_request) {
            self.start_connection(workspace, source, cx);
        }
    }

    pub(super) fn start_connection(
        &mut self,
        workspace: &WorkspaceView,
        source: ConnectHost,
        cx: &Context<Desktop>,
    ) {
        let Some(pool) =
            RemoteConnections::for_view(workspace.view(), cx).map(RemoteConnections::pool)
        else {
            return;
        };
        let Some(palette) = self.palette.as_mut().filter(|p| !p.busy()) else {
            return;
        };

        palette.notice = None;

        let task = window::with_progress(
            cx,
            move |questions| pool.connect_host(source, Some(questions)),
            |app, question| {
                if let Some(palette) = &mut app.overlay.palette {
                    if let HostTask::Connecting {
                        question: pending, ..
                    } = &mut palette.host_task
                        && let Some(answer) = question.answer
                    {
                        *pending = Some((mem::take(&mut palette.query), answer));
                    }
                    palette.notice = Some(question.message);
                }
            },
            move |app, result, cx| {
                match result {
                    Ok(connected) => {
                        app.overlay
                            .dismiss_palette(&mut app.workspace, &mut app.input);
                        let name = connected.name.unwrap_or_else(|error| {
                            app.feedback
                                .show(format!("Could not save host. {error}"), cx);
                            "Remote host".into()
                        });
                        app.machines.open(connected.host, name, None, cx);
                    }
                    Err(error) => {
                        if let Some(palette) = &mut app.overlay.palette {
                            if let HostTask::Connecting {
                                question: Some((destination, _)),
                                ..
                            } = mem::take(&mut palette.host_task)
                            {
                                palette.query = destination;
                            }
                            palette.notice = Some(error.to_string());
                        }
                    }
                }

                cx.notify();
            },
        );
        palette.host_task = HostTask::Connecting {
            _task: task,
            question: None,
        };
    }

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
                page: Page::Connect(if cfg!(any(target_os = "ios", target_os = "android")) {
                    ConnectionEntry::Invite
                } else {
                    ConnectionEntry::Ssh
                }),
                notice,
                ..Default::default()
            },
        );
    }
}
