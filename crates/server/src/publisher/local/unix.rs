use crate::publisher::{Error, Result};
use kade_transport::{ExistingSocket, SocketPath, local};
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;
use std::{fs, io};
use tokio::net::{UnixListener, UnixStream};

pub(in crate::publisher) fn workspace_socket(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(local::address(path)?)?
        .file_type()
        .is_socket()
    {
        return Err(Error::MissingSocket);
    }
    Ok(())
}

pub(in crate::publisher) async fn connect(path: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(local::address(path)?).await
}

pub(in crate::publisher) struct OwnerListener {
    listener: UnixListener,
    _path: SocketPath,
}

impl OwnerListener {
    pub(in crate::publisher) fn bind(path: &Path) -> io::Result<Self> {
        let address = local::address(path)?;
        let path = address.as_ref();
        if let Some(old) = ExistingSocket::at(path)? {
            old.reclaim(local::UnixStream::connect(path))?;
        }
        let (listener, guard) = SocketPath::bind(path)?;
        Ok(Self {
            listener: UnixListener::from_std(listener)?,
            _path: guard,
        })
    }

    pub(in crate::publisher) async fn accept(&self) -> io::Result<UnixStream> {
        self.listener.accept().await.map(|(stream, _)| stream)
    }
}
