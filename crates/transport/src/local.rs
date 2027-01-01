//! Bind and connect to per-user workspace services.

pub mod listener;

#[cfg(target_os = "linux")]
use std::borrow::Cow;
#[cfg(target_os = "linux")]
use std::fs::File;
use std::io;
pub use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::{ffi::OsStr, path};

/// Connect to a local service using its full filesystem path.
///
/// # Errors
/// Fails when the directory or local service cannot be reached.
pub fn connect(path: impl AsRef<Path>) -> io::Result<UnixStream> {
    let path = address(path.as_ref())?;
    UnixStream::connect(path)
}

/// Keep any directory handle alive until the bind or connect completes.
///
/// # Errors
/// Rejects a long address without an accessible parent.
pub fn address(path: &Path) -> io::Result<impl AsRef<Path> + '_> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    return Ok(path);
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd as _;

        struct Address<'a> {
            path: Cow<'a, Path>,
            _parent: Option<File>,
        }

        impl AsRef<Path> for Address<'_> {
            fn as_ref(&self) -> &Path {
                &self.path
            }
        }

        if path.as_os_str().len() >= 108 {
            let directory = File::open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
            let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let alias =
                PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
            return Ok(Address {
                path: alias.into(),
                _parent: Some(directory),
            });
        }
        Ok(Address {
            path: path.into(),
            _parent: None,
        })
    }
    #[cfg(target_os = "macos")]
    {
        let path = path::absolute(path)?;
        let parent = path
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?
            .canonicalize()?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let full = parent.join(name);
        if full.as_os_str().len() < 104 {
            return Ok(full);
        }
        short_socket_path(&parent, name)
    }
}

#[cfg(target_os = "macos")]
fn short_socket_path(dir: &Path, name: &OsStr) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;

    let owner = kade_paths::check_private_directory(dir)?;
    let private = PathBuf::from(format!("/tmp/kade-{:x}-{:x}", owner.dev(), owner.ino()));
    kade_paths::private_directory(&private)?;
    Ok(private.join(name))
}
