//! Parse the command line and start the native application.

#[cfg(not(target_os = "macos"))]
use crate::hosts::HostDeck;
use crate::hosts::{RemoteConnections, WindowSpec};
#[cfg(target_os = "macos")]
use crate::platform::macos;
use crate::running_pair::RunningPair;
use crate::window::APP_ID;
use crate::{hosts, notifications, settings, updates};
use kade_client::update;

use crate::connection::Host;
#[cfg(feature = "frame-trace")]
use crate::frame_recorder;
use crate::{components, connection};
use anyhow::{Context as _, Result, bail};
use kade_client::connection::{Access, ClientPool, Destination};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::{env, io};

const USAGE: &str = "kade-desktop [--local | --host-dir DIRECTORY | --iroh HOST_KEY | --iroh-stdin]...

kade-desktop config check|show [FILE]

With no arguments Kade restores the last open windows and machines. Repeat --iroh to open multiple hosts in one window. Add --local to include this computer. --host-dir connects to a local workspace socket.

To pair a device, run kade peer serve --pair-qr on the host. Read the invitation from standard input with --iroh-stdin. Use --iroh with a host public key after pairing.";

enum Source {
    Other(Host),
    Remote(Destination),
}

/// Run the desktop or its command-line subcommand with the process arguments.
///
/// # Errors
/// Returns an error for invalid arguments or when the requested operation fails.
#[cfg(not(target_os = "android"))]
pub fn run() -> Result<()> {
    start(gpui_platform::application)
}

/// Start the shared workspace in an Android activity.
///
/// # Errors
/// Returns an error if the workspace cannot start.
#[cfg(target_os = "android")]
pub fn run(app: gpui::Application) -> Result<()> {
    start(|| app)
}

fn start(application: impl FnOnce() -> gpui::Application) -> Result<()> {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return launch(Vec::new(), application);
    }
    use kade_client::pairing::ssh;
    if let Some(answer) = ssh::helper()? {
        print!("{answer}");
        return Ok(());
    }
    if let Err(error) = updates::relaunch() {
        if kade_release::Feed::packaged()?.is_some() {
            return Err(error).context("Cannot open the selected signed Kade release");
        }
        tracing::warn!(%error, "Opening the original Kade package");
    }
    let mut args = env::args().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "config") {
        return settings::inspect(args.skip(1));
    }

    let mut hosts = Vec::new();

    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("Missing value for {flag}"))
        };

        match flag.as_str() {
            "--version" | "-V" => {
                println!("kade-desktop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            "--local" => hosts.push(Source::Other(connection::this_computer()?)),
            "--iroh" => {
                let target = value()?.parse::<Destination>()?;
                if target.is_invitation() {
                    bail!("Use --iroh-stdin for pairing invitations");
                }
                hosts.push(Source::Remote(target));
            }
            "--iroh-stdin" => {
                hosts.push(Source::Remote(Destination::read(io::stdin().lock())?));
            }
            "--host-dir" => {
                hosts.push(Source::Other(connection::workspace(value()?.into())?));
            }
            _ => bail!("Unknown option {flag}\n{USAGE}"),
        }
    }

    launch(hosts, application)
}

fn pending_update(
    windows: &[WindowSpec],
    running: Option<&RunningPair>,
) -> Option<update::Pending> {
    let directory = windows
        .iter()
        .flat_map(|window| &window.machines)
        .map(|(host, _)| host)
        .filter(|host| host.is_this_computer())
        .find_map(Host::workspace_directory)?;
    if !running?.cli().is_file() {
        return None;
    }
    update::check(directory)
        .inspect_err(|_| tracing::warn!("Cannot check the local server for updates"))
        .ok()
        .flatten()
}

fn launch(hosts: Vec<Source>, application: impl FnOnce() -> gpui::Application) -> Result<()> {
    use gpui::AppContext as _;

    let running = RunningPair::current();
    let clients = ClientPool::default();
    let access = Access::load();
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for source in hosts {
        let host = match source {
            Source::Other(host) => host,
            Source::Remote(target) => Host::remote(Arc::new(clients.open(target)?)),
        };
        if seen.insert(host.identity().to_owned()) {
            unique.push(host);
        }
    }

    let hosts::preferences::Launch { windows, directory } =
        hosts::initial_windows(unique, &clients, &access)?;
    let update = pending_update(&windows, running.as_ref().ok().copied());
    let startup_error = Rc::new(RefCell::new(None));
    let window_error = Rc::clone(&startup_error);
    #[cfg(feature = "frame-trace")]
    let trace_file = frame_recorder::open()?;

    #[cfg(target_os = "macos")]
    let handoff = macos::handoff::register();

    let desktop_application = application();
    #[cfg(target_os = "macos")]
    let folders = macos::folders::register(desktop_application.on_reopen(macos::reopen));
    desktop_application
        .with_assets(components::Icons)
        .run(move |cx| {
            #[cfg(feature = "frame-trace")]
            if let Some(file) = trace_file
                && let Err(error) = frame_recorder::record(cx, file)
            {
                *window_error.borrow_mut() = Some(error);
                cx.quit();
                return;
            }

            cx.set_app_identity(APP_ID, "Kade");
            #[cfg(target_os = "macos")]
            {
                macos::install(cx);
                if let Some(handoff) = handoff {
                    macos::handoff::install(cx, handoff, access.remote());
                }
            }

            let closing = clients.clone();
            cx.on_app_quit(move |cx| {
                let clients = closing.clone();
                cx.background_spawn(async move { clients.close() })
            })
            .detach();

            let hosts = RemoteConnections::new(clients, access, directory, cx);
            cx.set_global(hosts);
            updates::install(running, cx);
            settings::watch(cx);
            cx.on_system_notification_response(|response, cx| {
                if response.tag == updates::NOTIFICATION_TAG {
                    updates::show(cx);
                    return;
                }

                notifications::open(&response.tag, cx);
            });

            register_fonts(cx);

            {
                #[cfg(target_os = "macos")]
                let opening = folders.open_initial_windows(windows, cx);
                #[cfg(not(target_os = "macos"))]
                let opening = HostDeck::open_windows(cx, windows);
                cx.spawn(async move |cx| match opening.await {
                    Ok(window) => {
                        if let Some(update) = update {
                            drop(window.update(cx, |deck, _, cx| deck.offer_update(update, cx)));
                        }
                    }
                    Err(error) => {
                        window_error
                            .borrow_mut()
                            .get_or_insert_with(|| error.context("Open Kade desktop window"));
                        cx.update(|cx| cx.quit());
                    }
                })
                .detach();
            }

            cx.activate(true);
        });

    startup_error.borrow_mut().take().map_or(Ok(()), Err)
}

pub(crate) fn register_fonts(cx: &gpui::App) {
    cx.text_system()
        .add_fonts(vec![
            Cow::Borrowed(components::FIRA_MONO),
            Cow::Borrowed(components::FIRA_CODE_NERD_MONO),
        ])
        .expect("register the terminal font");
}
