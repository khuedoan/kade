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
use crate::actions::Command;
use crate::connection::{self, Host};
use crate::hosts::{HostDeck, WindowSpec, activate};
use crate::window::Desktop;
use anyhow::{Context as _, Result, ensure};
use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _, Application, AsyncApp, Entity, Task, WindowHandle};
use kade_client::api::{request_id, window_id};
use kade_client::host::WindowLaunch;
use kade_client::session::structure::LaunchDirectory;
use kade_protocol::api::block::LaunchOptions;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::session::InitialWindow;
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

    fn ensure_available(&self) -> Result<()> {
        ensure!(self.directory.path().is_dir(), "The folder is unavailable");
        Ok(())
    }

    fn launch(self, host: &Host, target: Option<(BootId, Option<SessionId>)>) -> Result<Placement> {
        ensure!(host.is_this_computer(), "Expected this Mac's workspace");
        self.ensure_available()?;
        let path = self.directory.into_path();

        let (epoch, session) = match target {
            Some(target) => target,
            None => (host.discover_epoch()?, None),
        };
        let id = window_id();
        let options = LaunchOptions {
            focus: Some(true),
            ..LaunchOptions::default()
        };

        let version = match self.destination {
            Destination::Tab => {
                host.launch_window(
                    epoch,
                    WindowLaunch {
                        request_id: request_id(),
                        id,
                        session,
                        directory: LaunchDirectory::Path(path),
                        program: None,
                        options,
                    },
                )?
                .version
            }
            Destination::Session => {
                host.create_session_with_window(
                    epoch,
                    None,
                    InitialWindow::Terminal {
                        id: Some(id),
                        name: None,
                        cwd: Some(path),
                        argv: None,
                        options,
                    },
                )?
                .version
            }
        };
        Ok(Placement { version, id })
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

fn local_view(cx: &App) -> Option<LocalView> {
    cx.window_stack()
        .unwrap_or_default()
        .into_iter()
        .chain(cx.windows())
        .find_map(|window| {
            let window = window.downcast::<HostDeck>()?;
            let deck = window.read(cx).ok()?;
            let desktop = deck
                .machines(cx)
                .find(|view| view.read(cx).workspace.host().is_this_computer())?;
            Some(LocalView {
                window,
                desktop: desktop.clone(),
            })
        })
}

fn launch(
    request: OpenFolder,
    host: Host,
    target: Option<(BootId, Option<SessionId>)>,
    cx: &AsyncApp,
) -> Task<Result<Placement>> {
    cx.background_spawn(async move { request.launch(&host, target) })
}

async fn open(request: OpenFolder, cx: &mut AsyncApp) -> Result<()> {
    let view = cx.update(|cx| local_view(cx));
    if let Some(view) = view {
        let (host, target) = cx.update(|cx| {
            let app = view.desktop.read(cx);
            app.input.check_control(&app.overlay)?;
            let workspace = &app.workspace;
            ensure!(workspace.can_add_tab(), "Cannot add a tab on this Mac");
            let target = workspace
                .catalog()
                .live_epoch()
                .map(|epoch| (epoch, workspace.current_session()));
            Ok::<_, anyhow::Error>((workspace.host().clone(), target))
        })?;
        return launch(request, host, target, cx)
            .await?
            .show(view, cx)
            .await;
    }

    let host = connection::this_computer()?;
    let placement = launch(request, host.clone(), None, cx).await?;
    let window = cx
        .update(|cx| HostDeck::open_windows(cx, vec![WindowSpec::new(vec![(host, None)])]))
        .await?;
    let desktop = cx.update(|cx| window.read(cx).map(|deck| deck.active(cx)))?;
    placement.show(LocalView { window, desktop }, cx).await
}

impl Placement {
    async fn show(&self, view: LocalView, cx: &mut AsyncApp) -> Result<()> {
        let (signal, changes) = async_channel::bounded(1);
        let _subscription = cx.update(|cx| {
            let signal = signal.clone();
            cx.observe(&view.desktop, move |_, _| {
                let _pending = signal.try_send(());
            })
        });
        let timer = cx.background_executor().timer(SHOW_TIMEOUT);
        let _timeout = cx.background_spawn(async move {
            timer.await;
            signal.close();
        });

        loop {
            let shown = view.window.update(cx, |deck, w, cx| {
                ensure!(
                    deck.machines(cx).any(|desktop| desktop == &view.desktop),
                    "The local workspace closed"
                );
                view.desktop.update(cx, |app, cx| {
                    let Some(version) = app.workspace.catalog().live_version() else {
                        return Ok(false);
                    };
                    ensure!(
                        version.epoch == self.version.epoch,
                        "The local workspace restarted"
                    );
                    if !version.observes(&self.version) {
                        return Ok(false);
                    }
                    app.input.check_control(&app.overlay)?;
                    ensure!(
                        app.workspace.catalog().live_window(self.id).is_some()
                            && app.try_run(&Command::OpenTab(self.id), w, cx),
                        "Cannot show the new tab"
                    );
                    activate(app, w, cx);
                    cx.activate(true);
                    Ok(true)
                })
            })??;
            if shown {
                return Ok(());
            }

            changes
                .recv()
                .await
                .context("The local workspace did not show the new tab")?;
        }
    }
}
