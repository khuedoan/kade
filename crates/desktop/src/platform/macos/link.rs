//! Decode public links into display actions.

#[cfg(test)]
mod tests;

use crate::hosts::{HostDeck, activate};
use crate::window::Desktop;
use anyhow::{Context as _, Result, bail, ensure};
use async_channel::Receiver;
use gpui::{App, AppContext as _, Application, AsyncApp, Context, Task};
use kade_client::connection::hosts::{self, SavedHost};
use kade_client::connection::{Access, PeerId};
use kade_client::host::Host;
use kade_client::workspace::Workspace;
use kade_protocol::{BootId, SessionId};
use std::fmt;

pub(crate) fn register_links(app: &Application) -> Receiver<SessionLink> {
    let (tx, links) = async_channel::bounded(16);
    app.on_open_urls(move |urls| {
        if let [url] = urls.as_slice()
            && let Some(link) = SessionLink::parse(url)
            && tx.try_send(link).is_err()
        {
            tracing::warn!("Cannot queue session link");
        }
    });
    links
}

pub(crate) fn serve_links(links: Receiver<SessionLink>, cx: &AsyncApp) {
    cx.spawn(async move |cx| {
        while let Ok(link) = links.recv().await {
            if let Err(error) = link.show(cx).await {
                tracing::warn!(%error, "Cannot open link");
                cx.update(|cx| {
                    if let Some(window) = super::front_window(cx) {
                        drop(window.update(cx, |deck, _, cx| {
                            deck.active(cx).update(cx, |app, cx| {
                                app.feedback.show(format!("Cannot open link. {error}"), cx);
                            });
                        }));
                    }
                });
            }
        }
    })
    .detach();
}

impl SessionLink {
    #[expect(
        clippy::future_not_send,
        reason = "Link display updates GPUI windows on the main thread"
    )]
    async fn show(self, cx: &AsyncApp) -> Result<()> {
        let saved = cx.update(|cx| self.saved_host(cx)).await?;
        cx.update(|cx| self.show_session(saved.as_ref(), cx))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Machine {
    Local,
    Saved(PeerId),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SessionLink {
    machine: Machine,
    boot: BootId,
    session: SessionId,
}

impl SessionLink {
    const PREFIX: &str = "kade://session/";

    pub(super) fn parse(url: &str) -> Option<Self> {
        let (machine, target) = url.strip_prefix(Self::PREFIX)?.split_once('/')?;
        let (boot, session) = target.split_once('/')?;
        let boot = boot.parse().ok()?;
        let session = session.parse().ok()?;
        let machine = if machine == "local" {
            Machine::Local
        } else {
            let peer = machine.parse::<PeerId>().ok()?;
            (peer.as_str() == machine).then_some(Machine::Saved(peer))?
        };
        Some(Self {
            machine,
            boot,
            session,
        })
    }

    pub(crate) fn current(host: &Host, catalog: &Workspace, session: SessionId) -> Option<Self> {
        let live = catalog.live()?;
        if !live.sessions.iter().any(|row| row.id == session) {
            return None;
        }

        let machine = match host.remote_client() {
            Some(client) if client.access_denied() => return None,
            Some(client) => Machine::Saved(client.target_id().clone()),
            None => Machine::Local,
        };
        Some(Self {
            machine,
            boot: live.version.epoch,
            session,
        })
    }

    fn resolve(&self, host: &Host, catalog: &Workspace) -> Option<SessionId> {
        (Self::current(host, catalog, self.session).as_ref() == Some(self)).then_some(self.session)
    }

    fn permitted(&self, saved: Option<&SavedHost>, access: &Access) -> bool {
        match &self.machine {
            Machine::Local => true,
            Machine::Saved(peer) => {
                access.remote() && saved.is_some_and(|host| host.key.id() == peer)
            }
        }
    }

    fn saved_host(&self, cx: &App) -> Task<Result<Option<SavedHost>>> {
        match &self.machine {
            Machine::Local => Task::ready(Ok(None)),
            Machine::Saved(peer) => {
                let peer = peer.clone();
                cx.background_spawn(async move {
                    let record = hosts::list()?
                        .into_iter()
                        .find(|host| host.key.id() == &peer);
                    Ok(Some(record.context("This machine is not saved in Kade")?))
                })
            }
        }
    }

    fn copy_url(&self, app: &Desktop, saved: Option<&SavedHost>) -> Result<String> {
        ensure!(
            self.permitted(saved, &app.machines.access),
            "Device policy blocks access to this machine"
        );
        let workspace = &app.workspace;
        self.resolve(workspace.host(), workspace.catalog())
            .context("The session is no longer available")?;
        Ok(self.to_string())
    }

    pub(crate) fn copy(self, cx: &Context<Desktop>) {
        let saved = self.saved_host(cx);
        Desktop::on_ready(cx, saved, move |app, result, cx| {
            match result.and_then(|saved| self.copy_url(app, saved.as_ref())) {
                Ok(url) => {
                    app.workspace.view().write_clipboard(url, cx);
                    app.feedback.show("Session link copied", cx);
                }
                Err(error) => app
                    .feedback
                    .show(format!("Cannot copy session link. {error}"), cx),
            }
        })
        .detach();
    }

    fn show_session(&self, saved: Option<&SavedHost>, cx: &mut App) -> Result<()> {
        let handles = cx
            .window_stack()
            .unwrap_or_default()
            .into_iter()
            .chain(cx.windows());
        for window in handles.filter_map(|window| window.downcast::<HostDeck>()) {
            let result = window.update(cx, |deck, w, cx| {
                let (view, session) = deck.machines(cx).find_map(|view| {
                    let app = view.read(cx);
                    let workspace = &app.workspace;
                    if !self.permitted(saved, &app.machines.access) {
                        return None;
                    }
                    let session = self.resolve(workspace.host(), workspace.catalog())?;
                    Some((view.clone(), session))
                })?;

                let active = deck.active(cx);
                let app = active.read(cx);
                if let Err(error) = app.input.check_control(&app.overlay) {
                    return Some(Err(error));
                }

                Some(view.update(cx, |app, cx| {
                    app.input.check_control(&app.overlay)?;
                    app.show_linked_session(session, cx);
                    activate(app, w, cx);
                    cx.activate(true);
                    Ok(())
                }))
            });
            if let Ok(Some(result)) = result {
                return result;
            }
        }

        bail!("The session is unavailable. Open its machine in Kade or copy a new link.")
    }
}

impl fmt::Display for SessionLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(Self::PREFIX)?;
        match &self.machine {
            Machine::Local => formatter.write_str("local")?,
            Machine::Saved(peer) => peer.fmt(formatter)?,
        }
        write!(formatter, "/{}/{}", self.boot, self.session)
    }
}
