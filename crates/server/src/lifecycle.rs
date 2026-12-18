mod update;

use crate::blocks::ProviderRegistry;
use crate::clients::Clients;
use crate::dispatch::RequestLog;
use crate::persistence::Store;
use crate::session::Sessions;
use crate::shell::Startup;
use crate::{Error, Result, Server, StartMode};
use kade_config::Config;
use kade_protocol::names::valid_host_name;
use kade_protocol::update::SOCKET;
use kade_session::BootId;
use kade_transport::local::{UnixListener, UnixStream};
use signal_hook::flag;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{env, io, thread};

const MAX_CONNECTIONS: usize = 512;

#[path = "lifecycle/unix.rs"]
mod os;

fn settings() -> Result<Config> {
    let dir = kade_paths::config()?;
    Ok(Config::load_for_host(&dir.join("config.lua"))?.unwrap_or_default())
}

/// Serve a workspace on a private Unix socket. On shutdown, save the layout
/// before stopping the shells.
///
/// # Errors
/// Returns an error if the host cannot lock the workspace, bind the socket,
/// register the signal handlers, restore the saved state or accept connections.
///
/// # Panics
/// Panics if a worker poisons the workspace lock or a background thread cannot start.
pub fn serve(path: &Path, initial: StartMode) -> Result<()> {
    serve_until(path, initial, |_| Ok(()), || false)
}

/// Lifecycle changes reported by a workspace under a service manager.
pub enum ServiceEvent<'a> {
    /// The workspace has finished restoring.
    Ready,
    /// The workspace has saved and will stop.
    Stopping,
    /// The workspace could not save and is still running.
    SaveFailed(&'a Error),
}

/// Serve a workspace under an external service manager.
///
/// Report lifecycle changes with `notify` and check `stop` in the listener loop.
/// Consume each stop request in `stop`. A failed save leaves the workspace running.
///
/// # Errors
/// Returns an error for a host failure or a service callback failure.
///
/// # Panics
/// Panics if a worker poisons the workspace lock or a background thread cannot start.
pub fn serve_managed(
    path: &Path,
    notify: impl FnMut(ServiceEvent<'_>) -> io::Result<()>,
    stop: impl FnMut() -> bool,
) -> Result<()> {
    serve_until(path, StartMode::Session, notify, stop)
}

enum Shutdown {
    Saved(Option<UnixStream>),
    Signal,
}

fn serve_until(
    path: &Path,
    initial: StartMode,
    mut notify: impl FnMut(ServiceEvent<'_>) -> io::Result<()>,
    stop: impl FnMut() -> bool,
) -> Result<()> {
    if let Some(stream) = run(path, initial, &mut notify, stop)? {
        update::stopped(stream)?;
    }
    Ok(())
}

fn run(
    path: &Path,
    initial: StartMode,
    notify: &mut impl FnMut(ServiceEvent<'_>) -> io::Result<()>,
    stop: impl FnMut() -> bool,
) -> Result<Option<UnixStream>> {
    let directory = path.parent().ok_or(Error::Directory)?;
    kade_paths::private_directory(directory)?;
    let name = path.file_name().ok_or(Error::Socket)?;
    if name == SOCKET {
        return Err(Error::Invalid("workspace socket name"));
    }
    let socket = kade_paths::canonicalize(directory)?.join(name);
    let path = socket.as_path();

    let _lock = kade_paths::lock(&directory.join("lock")).map_err(Error::Lock)?;
    let (control, _control_path) = os::bind(&directory.join(SOCKET))?;
    let (listener, _path) = os::bind(path)?;
    let stopping = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGINT, libc::SIGTERM] {
        flag::register(signal, Arc::clone(&stopping))?;
    }

    let wait = os::poll(&listener)?;
    let store = Store::open(path).map_err(Error::Open)?;
    let config = settings().unwrap_or_else(|error| {
        tracing::warn!(code = ?error.code(), "Cannot load host settings");
        Config::default()
    });
    os::reserve_workspace_descriptors();
    let providers = ProviderRegistry::from_environment()?;
    let state = Arc::new(Server::new(socket, config, store, providers, stopping));

    // A shell can open its startup file after the workspace has finished restoring.
    let startup_files = Startup::default();
    state
        .sessions
        .restore(initial, &startup_files)
        .map_err(|cause| Error::Restore(Box::new(cause)))?;

    if state.sessions.persistent() {
        let sessions = Arc::clone(&state.sessions);
        thread::spawn(move || sessions.watch_directories());
    }
    let sessions = Arc::clone(&state.sessions);
    thread::Builder::new()
        .name("kade-undo".into())
        .spawn(move || sessions.watch_undo())?;

    let shutdown = notify(ServiceEvent::Ready)
        .map_err(Error::from)
        .and_then(|()| state.listen(&listener, &control, initial, wait, stop, notify));

    let saved = matches!(shutdown, Ok(Shutdown::Saved(_)));
    let reported = if saved {
        notify(ServiceEvent::Stopping)
    } else {
        Ok(())
    };
    state.sessions.shutdown(saved);
    state.providers.wait_for_shutdown();
    reported?;
    Ok(match shutdown? {
        Shutdown::Saved(reply) => reply,
        Shutdown::Signal => None,
    })
}

impl Server {
    pub(crate) fn new(
        socket: PathBuf,
        config: Config,
        store: Option<Store>,
        providers: ProviderRegistry,
        stopping: Arc<AtomicBool>,
    ) -> Self {
        let runtime = BootId(crate::fresh_id());
        let events = Arc::default();
        let activity_change = Arc::default();
        let sessions = Arc::new(Sessions::new(
            runtime,
            socket.clone(),
            config,
            store,
            Arc::clone(&stopping),
            Arc::clone(&events),
            Arc::clone(&activity_change),
        ));
        Self {
            request_log: RequestLog::default(),
            clients: Clients::default(),
            events,
            sessions,
            providers,
            activity_change,

            epoch: runtime,
            name: env::var("KADE_HOST_NAME")
                .ok()
                .or_else(os::name)
                .map(|name| name.trim().trim_end_matches(".local").to_owned())
                .filter(|name| valid_host_name(name)),

            socket,
            stopping,
        }
    }

    fn start_connection(self: &Arc<Self>, mut stream: UnixStream, permit: Arc<()>) {
        let state = Arc::clone(self);
        if let Err(error) = thread::Builder::new().spawn(move || {
            state.handle_connection(&mut stream);
            drop(permit);
        }) {
            tracing::warn!(kind = ?error.kind(), "Cannot start workspace connection");
        }
    }

    fn listen(
        self: &Arc<Self>,
        listener: &UnixListener,
        control: &UnixListener,
        mode: StartMode,
        mut wait: impl FnMut(update::Watch<'_>) -> io::Result<()>,
        mut stop: impl FnMut() -> bool,
        notify: &mut impl FnMut(ServiceEvent<'_>) -> io::Result<()>,
    ) -> Result<Shutdown> {
        let slots = Arc::new(());
        let connections = || Arc::strong_count(&slots) - 1;
        let mut inbox = update::Inbox::new(control);

        while !self.stopping.load(Ordering::Relaxed) {
            if stop() {
                match self.sessions.prepare_shutdown() {
                    Ok(()) => return Ok(Shutdown::Saved(None)),
                    Err(error) => notify(ServiceEvent::SaveFailed(&error))?,
                }
            }
            match self.management_request(&mut inbox, mode, connections()) {
                Ok(Some(stream)) => return Ok(Shutdown::Saved(Some(stream))),
                Ok(None) => (),
                Err(error) => {
                    tracing::warn!(code = ?error.code(), "Cannot process host management request");
                }
            }

            match listener.accept() {
                Ok((stream, _)) => {
                    if connections() < MAX_CONNECTIONS {
                        self.start_connection(stream, Arc::clone(&slots));
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    wait(inbox.watch())?;
                }
                Err(error) => {
                    let Some(delay) = kade_transport::accept_retry(&error) else {
                        return Err(error.into());
                    };
                    if !delay.is_zero() {
                        tracing::warn!(
                            event = "listener_backoff",
                            retry_ms = delay.as_millis(),
                            "Workspace file limit reached"
                        );
                        thread::sleep(delay);
                    }
                }
            }
        }
        Ok(Shutdown::Signal)
    }
}
