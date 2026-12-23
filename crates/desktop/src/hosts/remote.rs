mod names;

use super::saved::Directory;
use super::windows::OpenWindows;
use crate::connection::Host;
use crate::workspace::View;
use async_channel::Receiver;
use gpui::{App, AppContext as _, Global};
use kade_client::Result;
use kade_client::connection::hosts::{HostKey, SavedHost};
use kade_client::connection::{Access, ClientPool};
use std::path::PathBuf;

pub(crate) struct RemoteConnections {
    access: Access,
    directory: Directory,
    clients: ClientPool,
    names: names::Names,
    pub(super) windows: OpenWindows,
}

impl Global for RemoteConnections {}

impl RemoteConnections {
    pub(crate) fn new(
        clients: ClientPool,
        access: Access,
        directory: Option<PathBuf>,
        cx: &App,
    ) -> Self {
        Self {
            windows: OpenWindows::new(directory, cx),
            directory: Directory::new(cx),
            clients,
            access,
            names: names::Names::new(cx),
        }
    }

    pub(crate) fn access(cx: &App) -> Access {
        cx.try_global::<Self>()
            .map_or_else(Access::unrestricted, |remote| remote.access.clone())
    }

    pub(super) fn for_view<'a>(view: &View, cx: &'a App) -> Option<&'a Self> {
        view.native_io().then(|| cx.try_global::<Self>()).flatten()
    }

    pub(super) fn pool(&self) -> ClientPool {
        self.clients.clone()
    }

    pub(super) fn load_saved_hosts(
        &self,
        forget: Option<HostKey>,
        refresh_home: bool,
        cx: &App,
    ) -> Receiver<Result<Vec<SavedHost>>> {
        let cached = self.directory.read(forget);
        let sync = (refresh_home && self.access.remote()).then(|| self.pool());
        let (updates, replies) = async_channel::bounded(2);
        cx.background_spawn(async move {
            let Ok(cached) = cached.recv().await else {
                return;
            };
            let sync = sync.filter(|_| cached.is_ok());
            if updates.try_send(cached).is_ok()
                && let Some(pool) = sync
            {
                let result = pool.refresh_hosts();
                drop(updates.try_send(result));
            }
        })
        .detach();
        replies
    }

    pub(crate) fn remember_host_name(view: &View, host: &Host, name: &str, cx: &App) {
        if let (Some(remote), Some(client)) = (Self::for_view(view, cx), host.remote_client()) {
            remote
                .names
                .update(client.target_id().clone(), name.to_owned());
        }
    }
}
