mod saved;

use self::saved::SavedUploads;
use super::{OwnerListener, exchange};
use crate::publisher::files::named::Lifetime;
use crate::publisher::{Error, Result, WriteGrant, WriteGrants};
use kade_transport::iroh::EndpointId;
use serde::{Deserialize, Serialize};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::{task, time};

const SOCKET: &str = "uploads.sock";
const MAX_REQUEST: u64 = 32 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// A request from the owner of an invitation or desktop SSH publisher.
#[derive(Deserialize, Serialize)]
pub enum UploadRequest {
    /// Allow uploads to a selected destination.
    Allow(WriteGrant),
    /// Allow uploads now and after a restart.
    Remember(WriteGrant),
    /// Read the configured destinations.
    List,
    /// Withdraw the grant for this directory.
    Withdraw(PathBuf),
}

#[derive(Deserialize, Serialize)]
enum Reply {
    Grants(Vec<WriteGrant>),
    Rejected(String),
}

/// Apply a request and return the invitation publisher's grants.
///
/// # Errors
/// Fails if the request is refused or the grant state cannot be read or updated.
/// A grant can only be allowed while the invitation publisher is running.
pub fn uploads(dir: Option<&Path>, request: &UploadRequest) -> Result<Vec<WriteGrant>> {
    if let Some(dir) = dir {
        let bytes = serde_json::to_vec(request)?;
        let reply = exchange(dir, SOCKET, &bytes, |stream| match serde_json::from_reader(
            BufReader::new(stream),
        )? {
            Reply::Grants(grants) => Ok(grants),
            Reply::Rejected(message) => Err(io::Error::other(message).into()),
        })?;
        if let Some(grants) = reply {
            return Ok(grants);
        }
    }

    match request {
        UploadRequest::Withdraw(path) => saved::withdraw(path),
        UploadRequest::List | UploadRequest::Allow(_) | UploadRequest::Remember(_) => {
            Err(io::Error::other("No running invitation or desktop SSH publisher. Use `kade peer uploads list --remembered` to view saved grants").into())
        }
    }
}

/// List the upload grants that the selected invitation publisher keeps across restarts.
///
/// # Errors
/// Fails if the selected publisher identity or the saved grants cannot be read.
pub fn remembered_uploads() -> Result<Vec<WriteGrant>> {
    saved::selected()?.map_or_else(|| Ok(Vec::new()), |path| saved::load(&path))
}

pub(super) struct Controller {
    saved: SavedUploads,
    pub(super) writes: WriteGrants,
}

impl Controller {
    pub(super) fn open(dir: &Path, publisher: EndpointId) -> Result<(OwnerListener, Arc<Self>)> {
        let saved = SavedUploads::lock(saved::path(publisher)?)?;
        let writes = WriteGrants::restore(saved.load()?, |path, error| {
            tracing::warn!(path = %path.display(), %error, "Remembered upload folder is unavailable");
        })?;
        let listener = OwnerListener::bind(&dir.join(SOCKET))?;
        Ok((listener, Arc::new(Self { saved, writes })))
    }

    fn apply(&self, request: UploadRequest) -> Result<Vec<WriteGrant>> {
        let save = |grants: Vec<WriteGrant>| self.saved.save(&grants);
        match request {
            UploadRequest::Allow(grant) => self.writes.allow(grant, Lifetime::Session, save)?,
            UploadRequest::Remember(grant) => {
                self.writes.allow(grant, Lifetime::Remembered, save)?;
            }
            UploadRequest::List => (),
            UploadRequest::Withdraw(path) => self.writes.withdraw(&path, save)?,
        }
        Ok(self.writes.list())
    }
}

pub(super) async fn serve(listener: OwnerListener, controller: &Arc<Controller>) -> Result<()> {
    loop {
        let mut stream = listener.accept().await?;
        let mut bytes = Vec::new();
        if !matches!(
            time::timeout(
                IO_TIMEOUT,
                (&mut stream).take(MAX_REQUEST + 1).read_to_end(&mut bytes)
            )
            .await,
            Ok(Ok(length)) if length as u64 <= MAX_REQUEST
        ) {
            continue;
        }
        let request = serde_json::from_slice(&bytes);
        let controller = Arc::clone(controller);
        let reply = task::spawn_blocking(move || {
            let result = request
                .map_err(Error::from)
                .and_then(|request| controller.apply(request));
            match result {
                Ok(choices) => Reply::Grants(choices),
                Err(error) => Reply::Rejected(error.to_string()),
            }
        })
        .await?;
        let reply = serde_json::to_vec(&reply)?;
        drop(time::timeout(IO_TIMEOUT, stream.write_all(&reply)).await);
    }
}
