//! The local account manages access through a private publisher socket.

mod uploads;

#[cfg(test)]
use super::local;
use super::local::{OwnerListener, Stop};
use super::{
    Access, Error, HANDSHAKE_LIMIT, Result, Services, Shared, UploadGrantSource, WriteGrants,
    serve_with_shared,
};
use kade_transport::iroh::listener::{Listener, Network};
use kade_transport::iroh::{EndpointId, address, identity};
use kade_transport::local as transport;
use std::collections::HashSet;
use std::future::pending;
use std::io::{self, BufReader, ErrorKind, Write as _};
use std::net::Shutdown;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::{task, time};
pub use uploads::{UploadRequest, remembered_uploads, uploads};

const SOCKET: &str = "publisher.sock";
const INVITE: &[u8] = b"invite";

/// Create one invitation through the publisher's private owner socket.
///
/// # Errors
/// Returns None if the publisher needs starting. Fails on an invalid reply.
pub fn invite(dir: &Path) -> Result<Option<String>> {
    let Some(invitation) = request(dir, INVITE)? else {
        return Ok(None);
    };
    let host = address::connection(&invitation)?;
    if host.addr.id != identity::device_id()? || host.token.is_none() {
        return Err(Error::Invitation);
    }
    Ok(Some(invitation))
}

/// Ask a running publisher to save the SSH user's device. None means it needs starting.
///
/// # Errors
/// Fails if the socket is inaccessible or the publisher does not return its public address.
pub fn authorize(dir: &Path, device: EndpointId) -> Result<Option<String>> {
    let Some(ticket) = request(dir, device.as_bytes())? else {
        return Ok(None);
    };
    if address::public_id(&ticket)? != identity::device_id()?.to_string() {
        return Err(Error::WrongPublisher);
    }
    Ok(Some(ticket))
}

fn request(dir: &Path, bytes: &[u8]) -> Result<Option<String>> {
    exchange(dir, SOCKET, bytes, |stream| {
        let ticket = address::read_ticket(BufReader::new(stream))?;
        match ticket.as_str() {
            "offline" => Err(Error::Offline),
            "save-failed" => Err(Error::Grant),
            _ => Ok(ticket),
        }
    })
}

fn exchange<T>(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    read: impl FnOnce(transport::UnixStream) -> Result<T>,
) -> Result<Option<T>> {
    match kade_paths::check_private_directory(dir) {
        Ok(_) => (),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let path = dir.join(name);
    let mut stream = match transport::connect(path) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(bytes)?;
    read_reply(stream, read).map(Some)
}

fn read_reply<T>(
    stream: transport::UnixStream,
    read: impl FnOnce(transport::UnixStream) -> Result<T>,
) -> Result<T> {
    if let Err(error) = stream.shutdown(Shutdown::Write)
        && error.kind() != ErrorKind::NotConnected
    {
        return Err(error.into());
    }
    read(stream)
}

/// Select who configures the publisher's named upload destinations.
pub enum Mode {
    /// Load grants the owner saved. Accept changes through the private owner socket.
    Local(Network),
    /// Use the grants supplied by the service owner.
    Managed {
        /// UDP port selected by the service owner.
        port: NonZeroU16,
        /// Configured destinations for this service.
        writes: WriteGrants,
    },
}

/// Serve a workspace until stopped. Report readiness after binding the sockets.
///
/// # Errors
/// Fails if the private workspace, publisher socket, identity or transport cannot be opened.
/// Also fails if notifying the caller of readiness fails.
pub async fn serve(dir: PathBuf, mode: Mode, ready: impl FnOnce() -> io::Result<()>) -> Result<()> {
    let _lock = super::publisher_lock(&dir)?;
    let access = Arc::new(Mutex::new(Access::open(
        HashSet::new(),
        kade_paths::device_grants()?,
    )?));
    let (endpoint, writes, source, uploads) = match mode {
        Mode::Local(network) => {
            let endpoint = Listener::bind(network, None, HANDSHAKE_LIMIT).await?;
            let (listener, controller) = uploads::Controller::open(&dir, endpoint.public_id())?;
            (
                endpoint,
                controller.writes.clone(),
                UploadGrantSource::Invitation,
                Some((listener, controller)),
            )
        }
        Mode::Managed { port, writes } => (
            Listener::bind(Network::DEFAULT, Some(port), HANDSHAKE_LIMIT).await?,
            writes,
            UploadGrantSource::Managed,
            None,
        ),
    };
    let shared = Shared::new(kade_paths::shared_hosts()?);
    let listener = OwnerListener::bind(&dir.join(SOCKET))?;
    let mut stop = Stop::listen()?;
    let mut services = Services::new(dir);
    services.writes = writes;
    services.upload_grant_source = source;
    let (upload_listener, upload_controller) = uploads.unzip();
    ready()?;
    let result = tokio::select! {
        result = requests(listener, &endpoint, &access) => result,
        result = async {
            match (upload_listener, upload_controller.as_ref()) {
                (Some(listener), Some(controller)) => uploads::serve(listener, controller).await,
                _ => pending().await,
            }
        } => result,
        () = serve_with_shared(&endpoint, services, Arc::clone(&access), shared) => Ok(()),
        () = stop.wait() => Ok(()),
    };
    endpoint.close().await;
    result
}

async fn requests(
    listener: OwnerListener,
    endpoint: &Listener,
    access: &Arc<Mutex<Access>>,
) -> Result<()> {
    loop {
        let mut stream = listener.accept().await?;
        let mut bytes = Vec::new();
        if !matches!(
            time::timeout(
                Duration::from_secs(2),
                (&mut stream).take(32).read_to_end(&mut bytes)
            )
            .await,
            Ok(Ok(_))
        ) {
            continue;
        }
        if bytes == INVITE {
            let mode = super::InvitationMode::Automatic;
            let Ok(token) = access.lock().expect("device access mutex").invite(mode) else {
                drop(stream.write_all(b"save-failed").await);
                continue;
            };
            let invitation = endpoint.bootstrap(Some(&token))?;
            drop(stream.write_all(invitation.as_bytes()).await);
            continue;
        }
        let Ok(key) = bytes.as_slice().try_into() else {
            continue;
        };
        let Ok(device) = EndpointId::from_bytes(key) else {
            continue;
        };
        let ticket = endpoint.bootstrap(None)?;
        let grants = Arc::clone(access);
        let result = task::spawn_blocking(move || {
            grants.lock().map_err(|_| Error::Unavailable)?.save(device)
        })
        .await?;
        if result.is_ok() {
            drop(stream.write_all(ticket.as_bytes()).await);
        } else {
            drop(stream.write_all(b"save-failed").await);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use iroh::{RelayMode, SecretKey};
    use kade_transport::iroh::listen;
    use std::fs;

    #[test]
    fn publisher_can_reply_and_close_before_the_requester_half_closes() -> Result<()> {
        use std::io::Read as _;

        for reply in [br#""saved""#.as_slice(), b"", br#""sav"#] {
            let (mut client, mut publisher) = transport::UnixStream::pair()?;
            client.write_all(&[1; 32])?;
            publisher.read_exact(&mut [0; 32])?;
            publisher.write_all(reply)?;
            drop(publisher);

            let result = read_reply(client, |stream| {
                Ok(serde_json::from_reader::<_, String>(stream)?)
            });
            if reply == br#""saved""# {
                assert_eq!(result?, "saved");
            } else {
                assert!(matches!(result, Err(Error::Json(_))));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn repeated_logins_save_one_revocable_grant() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("devices");
        let endpoint = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
        let id = endpoint.id();
        let endpoint = Listener::from_endpoint(endpoint, HANDSHAKE_LIMIT);
        let device = SecretKey::generate().public();
        let access = Arc::new(Mutex::new(Access::open(HashSet::new(), path.clone())?));
        let path_to_socket = root.path().join(SOCKET);
        let listener = OwnerListener::bind(&path_to_socket)?;
        let login = async {
            for _ in 0..2 {
                let mut client = local::connect(&path_to_socket).await?;
                client.write_all(device.as_bytes()).await?;
                let mut ticket = String::new();
                client.read_to_string(&mut ticket).await?;
                assert_eq!(address::public_id(&ticket)?, id.to_string());
            }
            let mut client = local::connect(&path_to_socket).await?;
            client.write_all(INVITE).await?;
            client.shutdown().await?;
            let mut invitation = String::new();
            client.read_to_string(&mut invitation).await?;
            let host = address::connection(&invitation)?;
            assert_eq!(host.addr.id, id);
            assert!(host.token.is_some());
            Ok::<_, anyhow::Error>(())
        };
        tokio::select! {
            result = requests(listener, &endpoint, &access) => result?,
            result = login => result?,
        }
        let mut reopened = Access::open(HashSet::new(), path.clone())?;
        assert!(reopened.allows(&device));
        fs::remove_file(path)?;
        assert!(reopened.refresh());
        assert!(!reopened.allows(&device));
        Ok(())
    }
}
