//! Dispatch native open requests after the first window is ready.

#![expect(
    clippy::future_not_send,
    reason = "The Services provider and GPUI windows stay on the main thread"
)]

mod native;
mod shortcuts;
#[cfg(test)]
mod tests;

use self::native::FolderServices;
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

pub(crate) fn register(app: &Application) -> OpenEvents {
    let (sender, inbox) = async_channel::bounded(PENDING_REQUESTS);
    let documents = sender.clone();
    app.on_open_urls(move |urls| {
        if let Err(error) =
            OpenRequest::from_urls(&urls).and_then(|request| native::send(&documents, request))
        {
            tracing::warn!(%error, "Cannot open URL");
        }
    });
    shortcuts::install(sender.clone());
    OpenEvents { sender, inbox }
}

enum OpenRequest {
    Folder(OpenFolder),
    Link(Link),
    Shortcut(shortcuts::Shortcut),
}

impl OpenRequest {
    fn from_urls(urls: &[String]) -> Result<Self> {
        if let [url] = urls
            && let Some(link) = Link::parse(url)
        {
            return Ok(Self::Link(link));
        }
        native::open_urls(urls).map(Self::Folder)
    }

    async fn open(self, cx: &mut AsyncApp) {
        match self {
            Self::Folder(folder) => {
                if let Err(error) = open(folder, cx).await {
                    report("Cannot open folder", &error, cx);
                }
            }
            Self::Link(link) => {
                if let Err(error) = link.show(cx).await {
                    report("Cannot open link", &error, cx);
                }
            }
            Self::Shortcut(shortcut) => shortcut.run(cx).await,
        }
    }
}

impl OpenEvents {
    pub(crate) fn open_initial_windows(
        self,
        mut windows: Vec<WindowSpec>,
        cx: &App,
    ) -> Task<Result<WindowHandle<HostDeck>>> {
        let provider = FolderServices::install(self.sender.clone());
        cx.spawn(async move |cx| {
            let (initial, deferred) = match self.inbox.try_recv() {
                Ok(OpenRequest::Folder(folder)) => {
                    let index = windows
                        .iter()
                        .position(|request| {
                            request
                                .machines
                                .iter()
                                .any(|(host, _)| host.is_this_computer())
                        })
                        .unwrap_or_default();
                    let request = &mut windows[index];
                    let initial = Self::prepare_startup(folder, &mut request.machines, cx).await;
                    if initial.is_ok() {
                        request.tab = None;
                    }
                    (initial, None)
                }
                request => (Ok(None), request.ok()),
            };
            let opening = cx.update(|cx| HostDeck::open_windows(cx, windows));
            let window = opening.await?;
            cx.spawn(async move |cx| {
                let _provider = provider;
                self.serve(initial, deferred, cx).await;
            })
            .detach();
            Ok(window)
        })
    }

    async fn prepare_startup(
        request: OpenFolder,
        machines: &mut Vec<(Host, Option<String>)>,
        cx: &AsyncApp,
    ) -> Result<Option<Placement>> {
        let local = machines.iter().find(|(host, _)| host.is_this_computer());
        let host = match local {
            Some((host, _)) => host.clone(),
            None => connection::this_computer()?,
        };

        let placement = launch(request, host.clone(), None, cx).await?;
        if local.is_none() {
            machines.insert(0, (host, None));
        }
        Ok(Some(placement))
    }

    async fn serve(
        self,
        initial: Result<Option<Placement>>,
        deferred: Option<OpenRequest>,
        cx: &mut AsyncApp,
    ) {
        let first = match initial {
            Ok(Some(placement)) => match cx.update(|cx| local_view(cx)) {
                Some(view) => placement.show(view, cx).await,
                None => Err(anyhow::anyhow!("No local Kade window")),
            },
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = first {
            report("Cannot open folder", &error, cx);
        }

        if let Some(request) = deferred {
            request.open(cx).await;
        }
        while let Ok(request) = self.inbox.recv().await {
            request.open(cx).await;
        }
    }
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

fn report(message: &str, error: &anyhow::Error, cx: &AsyncApp) {
    tracing::warn!(%error, "{message}");
    cx.update(|cx| {
        if let Some(window) = front_window(cx) {
            drop(window.update(cx, |deck, _, cx| {
                deck.active(cx).update(cx, |app, cx| {
                    app.feedback.show(format!("{message}. {error}"), cx);
                });
            }));
        }
    });
}
