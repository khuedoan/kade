//! Listener ownership and socket cleanup.

use rustix::fs::{self as unix_fs, Mode, OFlags};
use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{self, Path, PathBuf};

/// Observing a socket does not give the caller permission to remove it.
pub struct ExistingSocket {
    path: PathBuf,
    device: u64,
    inode: u64,
    // Linux can reuse an inode immediately after unlink, even before this guard drops.
    #[cfg(target_os = "linux")]
    _node: fs::File,
}

impl ExistingSocket {
    /// Remember the device and inode of a socket. A missing path returns `None`.
    ///
    /// # Errors
    /// Fails if the path has another file type or the lookup fails.
    pub fn at(path: &Path) -> io::Result<Option<Self>> {
        match Self::open(path) {
            Ok(socket) => Ok(Some(socket)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn open(path: &Path) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let (meta, node) = {
            let node = fs::File::from(unix_fs::open(
                path,
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            (node.metadata()?, node)
        };
        #[cfg(not(target_os = "linux"))]
        let meta = fs::symlink_metadata(path)?;

        if !meta.file_type().is_socket() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("{} is not a socket", path.display()),
            ));
        }

        Ok(Self {
            path: path.to_owned(),
            device: meta.dev(),
            inode: meta.ino(),
            #[cfg(target_os = "linux")]
            _node: node,
        })
    }

    /// Call under the listener lock with the result of connecting to this path.
    ///
    /// # Errors
    /// Fails for a live listener, an inconclusive probe, or a change to the
    /// socket that prevents safe removal.
    pub fn reclaim<T>(self, probe: io::Result<T>) -> io::Result<()> {
        match probe {
            Ok(_) => Err(io::Error::new(
                ErrorKind::AddrInUse,
                format!("A process is already listening at {}", self.path.display()),
            )),
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                if !self.remove_if_unchanged()? {
                    return Err(io::Error::new(
                        ErrorKind::AlreadyExists,
                        "The listener path changed",
                    ));
                }
                Ok(())
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn remove_if_unchanged(&self) -> io::Result<bool> {
        let current = fs::symlink_metadata(&self.path)?;
        if !current.file_type().is_socket()
            || current.dev() != self.device
            || current.ino() != self.inode
        {
            return Ok(false);
        }

        fs::remove_file(&self.path)?;
        Ok(true)
    }
}

/// Remove the socket on drop only if its path still names the original socket.
#[must_use = "Keep the socket path until the listener stops"]
pub struct SocketPath {
    socket: ExistingSocket,
    #[cfg(target_os = "linux")]
    _parent: fs::File,
}

impl SocketPath {
    /// Publish a nonblocking listener with owner-only permissions.
    ///
    /// # Errors
    /// Fails if the path is invalid, the private bind fails or the listener
    /// cannot be published without replacing an existing entry.
    #[cfg(target_os = "linux")]
    pub fn bind(path: &Path) -> io::Result<(UnixListener, Self)> {
        use std::os::fd::AsRawFd as _;

        let path = path::absolute(path)?;
        SocketAddr::from_pathname(&path)?;
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidInput, "Choose a local Unix socket path")
        })?;
        let name = path.file_name().ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidInput, "Choose a local Unix socket name")
        })?;

        let directory = fs::File::from(unix_fs::open(
            parent,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY,
            Mode::empty(),
        )?);
        let parent = Path::new("/proc/self/fd").join(directory.as_raw_fd().to_string());

        let (listener, socket) = Self::publish(&parent, name)?;
        Ok((
            listener,
            Self {
                socket,
                _parent: directory,
            },
        ))
    }

    fn publish(parent: &Path, name: &OsStr) -> io::Result<(UnixListener, ExistingSocket)> {
        let private = tempfile::Builder::new()
            .prefix(".kade-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)?;
        let backing = private.path().join("s");
        let listener = UnixListener::bind(&backing)?;
        listener.set_nonblocking(true)?;
        fs::set_permissions(&backing, Permissions::from_mode(0o600))?;

        let mut socket = ExistingSocket::open(&backing)?;
        socket.path = parent.join(name);
        fs::hard_link(&backing, &socket.path)?;
        Ok((listener, socket))
    }

    /// The caller must supply a private workspace directory.
    ///
    /// # Errors
    /// Fails if the listener cannot bind or set owner-only permissions and
    /// nonblocking mode.
    #[cfg(not(target_os = "linux"))]
    pub fn bind(path: &Path) -> io::Result<(UnixListener, Self)> {
        let path = path::absolute(path)?;
        let listener = UnixListener::bind(&path)?;
        let socket = Self {
            socket: ExistingSocket::open(&path)?,
        };

        listener.set_nonblocking(true)?;
        fs::set_permissions(path, Permissions::from_mode(0o600))?;

        Ok((listener, socket))
    }
}

impl Drop for SocketPath {
    fn drop(&mut self) {
        if let Err(error) = self.socket.remove_if_unchanged()
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(kind = ?error.kind(), "Cannot remove the workspace socket");
        }
    }
}

/// A socket location in a private directory. Replacing the directory invalidates the location.
pub struct ForwardSocket {
    path: PathBuf,
    directory: fs::File,
}

impl ForwardSocket {
    /// Check the socket's parent and remember its identity.
    ///
    /// # Errors
    /// Fails for a missing or shared directory or an ancestor other users can replace.
    pub fn try_new(path: &Path) -> io::Result<Self> {
        let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
        let parent = path
            .parent()
            .ok_or(ErrorKind::InvalidInput)?
            .canonicalize()?;
        let path = parent.join(name);
        SocketAddr::from_pathname(&path)?;

        let directory = fs::File::from(unix_fs::open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let socket = Self { path, directory };
        socket.check_location()?;
        Ok(socket)
    }

    /// Get an existing socket without following a link at its name.
    ///
    /// # Errors
    /// Fails if the directory changed or the socket does not exist.
    pub fn target(&self) -> io::Result<&Path> {
        self.check_location()?;
        if !fs::symlink_metadata(&self.path)?.file_type().is_socket() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Expected a Unix socket",
            ));
        }
        Ok(&self.path)
    }

    /// Publish an owner-only listener at the granted location.
    ///
    /// # Errors
    /// Fails if the directory changes or the name is already in use.
    pub fn bind(&self) -> io::Result<(UnixListener, SocketPath)> {
        self.check_location()?;
        #[cfg(target_os = "linux")]
        {
            SocketPath::bind(&self.path)
        }

        #[cfg(not(target_os = "linux"))]
        {
            let parent = self.path.parent().ok_or(ErrorKind::InvalidInput)?;
            let name = self.path.file_name().ok_or(ErrorKind::InvalidInput)?;
            let (listener, socket) = SocketPath::publish(parent, name)?;
            Ok((listener, SocketPath { socket }))
        }
    }

    /// Check that the granted directory still has the same identity and permissions.
    ///
    /// # Errors
    /// Fails if the directory changes or another user can replace it.
    pub fn check_location(&self) -> io::Result<()> {
        let parent = self.path.parent().ok_or(ErrorKind::InvalidInput)?;
        let granted = self.directory.metadata()?;
        let current = kade_paths::check_private_directory(parent)?;
        if current.dev() != granted.dev() || current.ino() != granted.ino() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "The granted socket directory changed",
            ));
        }

        for ancestor in parent.ancestors().skip(1) {
            let metadata = fs::symlink_metadata(ancestor)?;
            if !metadata.is_dir()
                || !(metadata.uid() == 0 || metadata.uid() == granted.uid())
                || metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0
            {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "Choose a socket directory protected from other users",
                ));
            }
        }
        Ok(())
    }
}
