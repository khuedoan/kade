//! Device grants belong to this computer, independent of the active terminal.
use crate::actions::{Command, CommandPaletteSelector, Invite, Page, Palette, PaletteItems};
use crate::connection::cli;
use crate::window::overlay::Overlay;
use crate::window::{Desktop, update_if_alive};
use crate::workspace::WorkspaceView;
use anyhow::Result;
use gpui::{AppContext as _, Context};
use kade_client::connection::PeerId;
use kade_client::host::devices;
use std::time::{Duration, Instant};

fn invitation(show_qr: bool) -> Result<Page> {
    let devices::Invitation { text, expires } = devices::invite(cli()?)?;
    Ok(Page::Share {
        show_qr,
        invite: Some(Invite {
            expires,
            copied_until: None,
            qr: crate::invitation_qr(&text)?.into(),
            text,
        }),
    })
}

fn devices(revoke: Option<&PeerId>) -> Result<Page> {
    let cli = cli()?;
    if let Some(id) = revoke {
        devices::revoke(cli, id)?;
    }
    Ok(Page::Devices(devices::list(cli)?))
}

impl Desktop {
    pub(crate) fn share_machine(&mut self, cx: &Context<Self>) {
        let show_qr = self
            .overlay
            .palette
            .as_ref()
            .is_some_and(|p| matches!(p.page, Page::Share { show_qr: true, .. }));
        self.device_request(
            Page::Share {
                invite: None,
                show_qr,
            },
            "Creating invite code…",
            move || invitation(show_qr),
            cx,
        );
    }

    pub(crate) fn paired_devices(&mut self, revoke: Option<PeerId>, cx: &Context<Self>) {
        self.device_request(
            Page::Devices(Vec::new()),
            "Loading devices…",
            move || devices(revoke.as_ref()),
            cx,
        );
    }

    fn device_request(
        &mut self,
        mode: Page,
        notice: &str,
        request: impl FnOnce() -> Result<Page> + Send + 'static,
        cx: &Context<Self>,
    ) {
        let mut palette = Palette::new(mode);
        palette.notice = Some(notice.into());
        palette.load = Some(Self::on_ready(
            cx,
            cx.background_spawn(async move { request() }),
            |app, result, cx| {
                match result {
                    Ok(mode) => {
                        let mut next = Palette::new(mode);
                        if let Some(invite) = next.page.active_invite() {
                            let expires = invite.expires;
                            let clock = cx.background_executor().clone();
                            next.load = Some(cx.spawn(async move |view, cx| {
                                loop {
                                    let remaining =
                                        expires.saturating_duration_since(Instant::now());
                                    clock.timer(remaining.min(Duration::from_secs(1))).await;
                                    update_if_alive(&view, cx, |_, cx| cx.notify());
                                    if Instant::now() >= expires {
                                        break;
                                    }
                                }
                            }));
                        }
                        app.overlay
                            .open_palette(&mut app.workspace, &mut app.input, next);
                    }
                    Err(error) if app.overlay.palette.as_ref().is_some_and(Palette::sharing) => {
                        let palette = app.overlay.palette.as_mut().expect("open share dialog");
                        palette.load = None;
                        palette.notice = Some(error.to_string());
                    }
                    Err(error) => {
                        app.overlay
                            .dismiss_palette(&mut app.workspace, &mut app.input);
                        app.feedback.show(error.to_string(), cx);
                    }
                }
                cx.notify();
            },
        ));
        self.overlay
            .open_palette(&mut self.workspace, &mut self.input, palette);
    }
}

impl Page {
    pub(crate) fn device_items(&self, query: &str) -> PaletteItems<'_> {
        match self {
            Self::Devices(ids) => CommandPaletteSelector {
                values: ids,
                name: |id| id.as_str(),
                subtitle: |_| "Revoke access…",
            }
            .items(query, |id| Command::ConfirmRevoke(id.clone())),
            Self::Share { .. } if self.active_invite().is_some() => {
                vec![(Command::CopyInvitation, "Copy code", "Enter")]
            }
            _ => Vec::new(),
        }
    }
}

impl Overlay {
    pub(crate) fn copy_invitation(&mut self, workspace: &WorkspaceView, cx: &Context<Desktop>) {
        if let Some(Page::Share {
            invite: Some(invite),
            ..
        }) = self.palette.as_mut().map(|p| &mut p.page)
            && Instant::now() < invite.expires
        {
            workspace.view().write_clipboard(invite.text.clone(), cx);
            invite.copied_until = Some(Instant::now() + Duration::from_secs(2));
        }
    }
}

impl WorkspaceView {
    pub(crate) const fn can_manage_devices(&self) -> bool {
        !cfg!(any(target_os = "ios", target_os = "android")) && self.view().native_io()
    }
}
