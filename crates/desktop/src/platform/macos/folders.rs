//! Dispatch native open requests after the first window is ready.

#![expect(
    clippy::future_not_send,
    reason = "The Services provider and GPUI windows stay on the main thread"
)]

mod native;
mod shortcuts;
use super::front_window;
use super::link::Link;
use super::local_directory::LocalDirectory;
use crate::connection::{self, Host};
use crate::hosts::{HostDeck, WindowSpec, activate};
use crate::window::Desktop;
use anyhow::{Context as _, Result, ensure};
use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _, Application, AsyncApp, Entity, Task, WindowHandle};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::{BootId, SessionId, WindowId};
use objc2_foundation::NSURL;
use std::time::Duration;

const PENDING_REQUESTS: usize = 16;
const SHOW_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct OpenEvents {
    sender: Sender<OpenRequest>,
    inbox: Receiver<OpenRequest>,
}

enum OpenRequest {
    Folder(OpenFolder),
    Link(Link),
    Shortcut(shortcuts::Shortcut),
}

#[derive(Clone, Copy)]
enum Destination {
    Tab,
    Session,
}

struct OpenFolder {
    destination: Destination,
    directory: LocalDirectory,
}

impl OpenFolder {
    fn from_url(url: &NSURL, destination: Destination) -> Result<Self> {
        Ok(Self {
            destination,
            directory: LocalDirectory::from_url(url)?,
        })
    }
}

struct Placement {
    version: CatalogVersion,
    id: WindowId,
}

struct LocalView {
    window: WindowHandle<HostDeck>,
    desktop: Entity<Desktop>,
}
