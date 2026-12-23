mod names;

use super::saved::Directory;
use super::windows::OpenWindows;
use crate::connection::Host;
use crate::workspace::View;
use gpui::{App, AppContext as _, Global};
use kade_client::connection::{Access, ClientPool};

pub(crate) struct RemoteConnections {
    access: Access,
    directory: Directory,
    clients: ClientPool,
    names: names::Names,
    pub(super) windows: OpenWindows,
}

impl Global for RemoteConnections {}

impl RemoteConnections {
    pub(super) fn for_view<'a>(view: &View, cx: &'a App) -> Option<&'a Self> {
        view.native_io().then(|| cx.try_global::<Self>()).flatten()
    }

    pub(crate) fn remember_host_name(view: &View, host: &Host, name: &str, cx: &App) {
        if let (Some(remote), Some(client)) = (Self::for_view(view, cx), host.remote_client()) {
            remote
                .names
                .update(client.target_id().clone(), name.to_owned());
        }
    }
}
