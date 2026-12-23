//! Decode public links into display actions.

use super::Activate;
use crate::window::Desktop;
use anyhow::{Context as _, Result, bail, ensure};
use gpui::{App, AppContext as _, AsyncApp, Context, Task};
use kade_client::connection::hosts::{self, SavedHost};
use kade_client::connection::{Access, PeerId};
use kade_client::host::Host;
use kade_client::workspace::Workspace;
use kade_protocol::{BootId, SessionId};
use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Link {
    Settings,
    Diagnostics,
    Session(SessionLink),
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
