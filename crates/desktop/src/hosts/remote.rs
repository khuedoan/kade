mod names;

use super::saved::Directory;
use super::windows::OpenWindows;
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
