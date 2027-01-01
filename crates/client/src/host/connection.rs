//! Select a route once. Each operation uses a new stream to the same workspace.

use super::Event;
use crate::api::{Subscription, WorkspaceReply};
use crate::connection::Client;
use crate::host::recovery::{Recovery, RetryDelay};
use crate::terminal::{Attachment, Opening};
use crate::{Connection, Endpoint, Error, Result, Stream, api};
use kade_protocol::api::discovery::{ProtocolPolicy, WorkspaceProtocol};
use kade_protocol::api::framing;
use kade_protocol::api::framing::launch;
use kade_protocol::api::request::{ApiRequest, ServerRequest};
use kade_protocol::api::server::ServerInfo;
use kade_protocol::terminal::{AttachRequest, PendingAttachment};
use kade_protocol::{BootId, ClientId};
use kade_transport::local;
use kade_transport::local::UnixStream;
use std::io::{self, Write as _};
use std::path::{self, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// A machine and the services available through its connection.
#[derive(Clone)]
pub struct Host {
    identity: Arc<str>,
    client: ClientId,
    route: Route,
    pub(super) watches: super::watch::Watches,
}

#[derive(Clone)]
enum Route {
    Remote(Arc<Client>),
    Workspace(Workspace),
}

#[derive(Clone)]
struct Workspace {
    socket: Arc<Path>,
    start: Option<fn() -> io::Result<()>>,
}

impl Workspace {
    fn socket(&self, timeout: Option<Duration>) -> Result<UnixStream> {
        let open = || local::connect(&self.socket);
        let socket = self
            .start
            .map_or_else(open, |start| {
                super::startup::connect(open, start, Duration::from_secs(5))
            })
            .map_err(|error| Error::Socket(self.socket.to_path_buf(), error))?;
        if timeout.is_some() {
            socket.set_read_timeout(timeout)?;
        }
        Ok(socket)
    }
}

/// Deadline for the terminal handshake.
pub const ATTACH_TIMEOUT: Duration = Duration::from_secs(20);

impl Host {
    pub(crate) const fn client_id(&self) -> ClientId {
        self.client
    }

    /// Use the default workspace and start it on demand.
    #[must_use]
    pub fn local(mut directory: PathBuf, start: fn() -> io::Result<()>) -> Self {
        directory.push("tty.sock");
        Self {
            client: ClientId(api::fresh_id()),
            watches: super::watch::Watches::default(),
            identity: "local".into(),
            route: Route::Workspace(Workspace {
                socket: directory.into(),
                start: Some(start),
            }),
        }
    }

    /// Connect to an existing workspace without starting a server.
    ///
    /// # Errors
    /// The absolute directory name must be valid UTF-8.
    pub fn directory(directory: impl AsRef<Path>) -> Result<Self> {
        Self::socket(directory.as_ref().join("tty.sock"))
    }

    /// Use the exact socket selected by a command or automation script.
    ///
    /// # Errors
    /// The absolute socket path must be valid UTF-8.
    pub fn socket(socket: impl AsRef<Path>) -> Result<Self> {
        let path = path::absolute(socket)?;
        let path = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => kade_paths::canonicalize(parent)
                .unwrap_or_else(|_| parent.to_owned())
                .join(name),
            _ => return Err(Error::HostPath),
        };
        let name = path.to_str().ok_or(Error::HostPath)?;
        Ok(Self {
            client: ClientId(api::fresh_id()),
            watches: super::watch::Watches::default(),
            identity: format!("socket:{name}").into(),
            route: Route::Workspace(Workspace {
                socket: path.into(),
                start: None,
            }),
        })
    }

    /// Use the authenticated peer for workspace, terminal, file and forwarding services.
    #[must_use]
    pub fn remote(client: Arc<Client>) -> Self {
        Self {
            client: ClientId(api::fresh_id()),
            watches: super::watch::Watches::default(),
            identity: Self::remote_identity(&client).into(),
            route: Route::Remote(client),
        }
    }

    /// Key for subscriptions, recovery and saved state. It stays fixed across reconnects.
    #[must_use]
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// True when files and network addresses are relative to another machine.
    #[must_use]
    pub const fn is_remote(&self) -> bool {
        matches!(self.route, Route::Remote(_))
    }

    /// True for the default workspace on this machine.
    #[must_use]
    pub const fn is_this_computer(&self) -> bool {
        match &self.route {
            Route::Remote(_) => false,
            Route::Workspace(workspace) => workspace.start.is_some(),
        }
    }

    /// Socket directory for local server lifecycle checks.
    #[must_use]
    pub fn workspace_directory(&self) -> Option<&Path> {
        self.workspace_socket()?.parent()
    }

    /// The selected workspace socket, when this host is a local process.
    #[must_use]
    pub fn workspace_socket(&self) -> Option<&Path> {
        match &self.route {
            Route::Workspace(workspace) => Some(&workspace.socket),
            Route::Remote(_) => None,
        }
    }

    /// Check that a workspace the user named has not moved before giving it desktop control.
    #[must_use]
    pub(crate) fn control_ready(&self) -> bool {
        if self.is_this_computer() {
            return true;
        }
        if let Some(dir) = self.workspace_directory() {
            return kade_paths::canonicalize(dir).is_ok_and(|path| path == dir);
        }
        !self.access_denied()
    }

    /// The peer refused this device. Retrying requires authorization.
    #[must_use]
    pub fn access_denied(&self) -> bool {
        self.remote_client()
            .is_some_and(|client| client.access_denied())
    }

    /// Access remote services when the host supplies them.
    #[must_use]
    pub const fn remote_client(&self) -> Option<&Arc<Client>> {
        if let Route::Remote(client) = &self.route {
            Some(client)
        } else {
            None
        }
    }

    /// Configuration key for a saved peer before the first workspace opens.
    #[must_use]
    pub fn remote_identity(client: &Client) -> String {
        format!("iroh:{}", client.target_id())
    }

    /// Coordinate reconnects across all views of this host.
    #[must_use]
    pub fn recovery(&self) -> Recovery {
        Recovery::new(Arc::clone(&self.identity))
    }

    /// Keep one catalog subscription alive until canceled or denied.
    pub fn watch_catalog(
        &self,
        endpoint: &Endpoint,
        canceled: impl Fn() -> bool,
        mut send: impl FnMut(Event) -> bool,
    ) {
        self.watch_catalog_with_errors(endpoint, &RetryDelay::default(), canceled, |event, _| {
            send(event)
        });
    }

    pub(crate) fn watch_catalog_with_errors(
        &self,
        endpoint: &Endpoint,
        retry_delay: &RetryDelay,
        canceled: impl Fn() -> bool,
        mut send: impl FnMut(Event, Option<Error>) -> bool,
    ) {
        self.recovery().catalog(
            endpoint,
            retry_delay,
            || !canceled(),
            || self.subscribe_catalog(&canceled),
            |event, failure| {
                let denied = failure.is_some() && self.access_denied();
                let failure = if denied { Some(Error::Denied) } else { failure };
                send(event, failure) && !denied
            },
        );
    }

    /// A new catalog connection supersedes all activity for the previous one.
    pub fn watch_activity(
        &self,
        endpoint: &Endpoint,
        connection: &Connection,
        canceled: impl Fn() -> bool,
        send: impl Fn(Event) -> bool,
    ) {
        self.recovery().activity(
            || endpoint.accepts(connection) && !canceled() && !self.access_denied(),
            || self.control(Duration::from_secs(10)),
            |result| send(Event::Activity(connection.clone(), result)),
        );
    }

    fn subscribe_catalog(&self, canceled: impl Fn() -> bool) -> Result<Subscription> {
        let timeout = Duration::from_secs(25);
        match self.remote_client() {
            Some(client) => {
                client.subscribe_catalog(ProtocolPolicy::Exact, Some(timeout), canceled)
            }
            None => Subscription::open(ProtocolPolicy::Exact, canceled, |request| {
                let mut link = self.control(timeout)?;
                link.write.write_all(request)?;
                link.write.flush()?;
                Ok(link)
            }),
        }
    }

    /// Check the protocol on the connection that carries the command.
    ///
    /// # Errors
    /// Reject failed discovery or an incomplete write. A failed command is never resent here.
    pub fn workspace_request<'a>(&self, command: &'a ApiRequest) -> Result<WorkspaceReply<'a>> {
        self.workspace_request_in_epoch(command, None)
    }

    /// Read the boot ID from the workspace selected by this host.
    ///
    /// # Errors
    /// Reject a connection failure, incompatible protocol, or missing host information.
    pub fn discover_epoch(&self) -> Result<BootId> {
        let request = ApiRequest::Server(ServerRequest::Info);
        Ok(self
            .workspace_request(&request)?
            .one::<ServerInfo>(b'm')?
            .epoch)
    }

    /// Open a terminal service stream with the first frame included in admission.
    ///
    /// # Errors
    /// Fails if the stream cannot be opened or the first frame cannot be sent.
    pub fn terminal_stream(&self, first: &[u8]) -> Result<Stream> {
        match &self.route {
            Route::Remote(client) => client.open_terminal_with(first, None),
            Route::Workspace(workspace) => {
                let mut socket = workspace.socket(None)?;
                socket.write_all(first)?;
                Ok(Stream::unix(socket)?)
            }
        }
    }

    /// Verify the process identity and leave the first terminal record unread.
    ///
    /// # Errors
    /// Reject a timeout, host refusal or replacement terminal.
    pub fn bind_terminal(&self, request: AttachRequest<'_>) -> Result<Stream> {
        let opening = Opening::try_new(request)?;
        let (_, stream) = match &self.route {
            Route::Remote(client) => {
                client.handshake(&opening, ATTACH_TIMEOUT, Opening::read_binding)?
            }
            Route::Workspace(workspace) => opening.handshake(
                workspace.socket(None)?,
                ATTACH_TIMEOUT,
                Opening::read_binding,
            )?,
        };
        Ok(stream)
    }

    /// Subscribe to full workspace snapshots without an idle deadline.
    ///
    /// # Errors
    /// Reject failed admission or an invalid first snapshot.
    pub fn catalog_feed(&self, policy: ProtocolPolicy) -> Result<Subscription> {
        self.remote_client().map_or_else(
            || Subscription::open(policy, || false, |first| self.terminal_stream(first)),
            |client| client.subscribe_catalog(policy, None, || false),
        )
    }

    /// Send a protocol-checked request. The reply stream has no idle deadline.
    ///
    /// # Errors
    /// Reject failed discovery or an incomplete write. The command is never replayed here.
    pub fn streaming_request<'a>(
        &self,
        command: &'a ApiRequest,
        policy: ProtocolPolicy,
    ) -> Result<WorkspaceReply<'a>> {
        match &self.route {
            Route::Remote(client) => client.workspace_request(command, None, None, policy),
            Route::Workspace(workspace) => {
                let timeout = Duration::from_secs(3);
                let ((read, mut socket), protocol, info) = api::open_workspace(
                    |first| {
                        let mut socket = workspace.socket(Some(timeout))?;
                        socket.set_write_timeout(Some(timeout))?;
                        socket.write_all(first)?;
                        Ok((socket.try_clone()?, socket))
                    },
                    policy,
                    Some(command),
                    None,
                )?;
                drop(read);
                socket.set_read_timeout(None)?;
                socket.set_write_timeout(None)?;
                tracing::debug!(operation = command.method(), "Sending workspace request");
                api::write_compatible(&mut socket, command, protocol)?;
                Ok(WorkspaceReply {
                    link: Stream::unix(socket)?,
                    command,
                    host: api::RequestHost {
                        epoch: info.epoch,
                        protocol,
                    },
                })
            }
        }
    }

    /// Check a queued change on the very stream that will carry it.
    ///
    /// # Errors
    /// Refuse a changed server run or an incomplete command.
    pub fn workspace_request_in_epoch<'a>(
        &self,
        command: &'a ApiRequest,
        expected: Option<BootId>,
    ) -> Result<WorkspaceReply<'a>> {
        let timeout = Duration::from_secs(30);
        if let Some(client) = self.remote_client() {
            return client.workspace_request(
                command,
                expected,
                Some(timeout),
                ProtocolPolicy::Exact,
            );
        }

        let mut link = self.control(timeout)?;
        let host = api::probe_in_epoch(&mut *link.read, &mut *link.write, expected)?;
        framing::write_command(&mut *link.write, command)?;
        Ok(WorkspaceReply {
            link,
            command,
            host: api::RequestHost {
                epoch: host.epoch,
                protocol: WorkspaceProtocol::Current,
            },
        })
    }

    /// Resume the same process, subject to this host's retry limits and access grant.
    pub(crate) fn resume(
        &self,
        request: &Opening,
        retry_delay: &RetryDelay,
        active: impl Fn() -> bool,
    ) -> Option<Attachment> {
        self.recovery().resume(
            self.is_remote(),
            retry_delay,
            || active() && !self.access_denied(),
            || {
                let attachment = self.open_attachment(request)?;
                if let PendingAttachment {
                    first: (b'e', message),
                    ..
                } = &attachment.pending
                {
                    return Err(kade_protocol::Rejection::decode(message)?.into());
                }
                Ok(attachment)
            },
        )
    }

    /// Open a combined launch and terminal stream.
    ///
    /// # Errors
    /// Reject a changed host or a failed launch.
    pub(super) fn open_launch(
        &self,
        request: &launch::Request,
    ) -> Result<(launch::Receipt, Stream)> {
        match &self.route {
            Route::Remote(client) => client.open_launch(request),
            Route::Workspace(workspace) => {
                let socket = workspace.socket(Some(Duration::from_secs(30)))?;
                let (_, receipt) = api::open_launch(request, &mut &socket, &mut &socket)?;

                socket.set_read_timeout(None).map_err(Error::unconfirmed)?;
                let link = Stream::unix(socket).map_err(Error::unconfirmed)?;
                Ok((receipt, link))
            }
        }
    }

    pub(crate) fn open_attachment(&self, opening: &Opening) -> Result<Attachment> {
        match &self.route {
            Route::Remote(client) => client.open_attachment(opening, ATTACH_TIMEOUT),
            Route::Workspace(workspace) => opening.unix(workspace.socket(None)?, ATTACH_TIMEOUT),
        }
    }

    pub(crate) fn control(&self, timeout: Duration) -> Result<Stream> {
        match &self.route {
            Route::Remote(client) => client.open_terminal(Some(timeout)),
            Route::Workspace(workspace) => Ok(Stream::unix(workspace.socket(Some(timeout))?)?),
        }
    }
}

#[cfg(test)]
#[test]
fn control_progresses_while_terminal_data_is_unread() -> Result<()> {
    use kade_transport::local::UnixListener;
    use std::io::{Read as _, Write as _};
    let dir = tempfile::tempdir()?;
    let listener = UnixListener::bind(dir.path().join("tty.sock"))?;
    let host = Host::directory(dir.path())?;
    let _terminal = host.control(Duration::from_secs(1))?;
    let (mut data, _) = listener.accept()?;
    data.write_all(b"pending")?;
    let mut command = host.control(Duration::from_secs(1))?;
    listener.set_nonblocking(true)?;
    let (mut control, _) = listener.accept()?;
    control.write_all(b"done")?;
    let mut result = [0; 4];
    command.read.read_exact(&mut result)?;
    assert_eq!(&result, b"done");
    Ok(())
}

#[cfg(test)]
#[test]
fn default_and_explicit_workspaces_accept_the_same_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = kade_paths::canonicalize(dir.path())?;
    let default = Host::local(path, || unreachable!());
    let explicit = Host::directory(dir.path())?;
    assert!(default.control_ready());
    assert!(explicit.control_ready());
    assert_eq!(
        explicit.workspace_directory(),
        default.workspace_directory()
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn a_workspace_key_does_not_change_when_a_link_moves() -> Result<()> {
    use std::fs;
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let alias = dir.path().join("current");
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    fs::create_dir(&first)?;
    fs::create_dir(&second)?;
    symlink(&first, &alias)?;
    let host = Host::directory(&alias)?;
    let original = Host::directory(&first)?;
    assert!(!host.is_this_computer());
    assert!(!host.is_remote());
    assert!(host.control_ready());
    assert!(Host::local(alias.clone(), || unreachable!()).control_ready());
    fs::remove_file(&alias)?;
    symlink(&second, &alias)?;
    assert_eq!(host.identity(), original.identity());
    assert_ne!(host.identity(), Host::directory(&alias)?.identity());
    assert_eq!(host.workspace_directory(), original.workspace_directory());
    fs::remove_dir(&first)?;
    symlink(&second, &first)?;
    assert!(!host.control_ready());
    Ok(())
}
