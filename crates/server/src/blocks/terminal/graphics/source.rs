//! Pin the source before reading it. A FIFO, device or socket must never be read.

use super::Medium;
use kade_terminal::graphics::IMAGE_LIMIT;
use rustix::fs::{self, AtFlags, Mode, OFlags};
use rustix::process;
use std::env;
use std::ffi::{OsStr, OsString};
#[cfg(target_os = "linux")]
use std::fs as std_fs;
use std::fs::File;
use std::io::{Error, ErrorKind, Result, SeekFrom};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

const SHM: &str = "/dev/shm";

fn invalid(reason: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, reason)
}

fn denied(reason: &'static str) -> Error {
    Error::new(ErrorKind::PermissionDenied, reason)
}

pub(super) struct Source {
    file: File,
    remove: Option<(OwnedFd, OsString)>,
}

fn path(name: &[u8], medium: Medium) -> Result<PathBuf> {
    let name = OsStr::from_bytes(name);

    if medium == Medium::Shared {
        if !cfg!(target_os = "linux") {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "Shared memory images require Linux",
            ));
        }
        let bytes = name.as_bytes();
        let name = bytes.strip_prefix(b"/").unwrap_or(bytes);
        if name.is_empty() || name.contains(&b'/') || matches!(name, b"." | b"..") {
            return Err(invalid("Invalid shared memory name"));
        }
        return Ok(Path::new(SHM).join(OsStr::from_bytes(name)));
    }

    let path = Path::new(name);
    if !path.is_absolute() {
        return Err(invalid("Expected an absolute image path"));
    }
    Ok(path.to_path_buf())
}

fn temporary(path: &Path) -> bool {
    let root = env::temp_dir();
    // The path is resolved. On macOS both temporary directories are behind a symbolic link.
    let root = root.canonicalize().unwrap_or(root);
    path.starts_with("/tmp")
        || path.starts_with("/private/tmp")
        || path.starts_with(SHM)
        || (root.parent().is_some() && path.starts_with(root))
}

struct Pinned {
    directory: OwnedFd,
    file: File,
    path: PathBuf,
}

/// Open a path without starting I/O, then reopen the same file for reading.
#[cfg(target_os = "linux")]
fn pin(parent: &Path, name: &OsStr, medium: Medium) -> Result<Pinned> {
    use rustix::fs::ResolveFlags;
    use std::os::fd::AsRawFd as _;

    let flags = OFlags::PATH | OFlags::CLOEXEC;
    let resolve = if medium == Medium::File {
        ResolveFlags::NO_MAGICLINKS
    } else {
        ResolveFlags::NO_SYMLINKS
    };

    let directory = fs::openat2(
        fs::CWD,
        parent,
        flags | OFlags::DIRECTORY,
        Mode::empty(),
        resolve,
    )?;
    let pinned = File::from(fs::openat2(
        &directory,
        name,
        flags,
        Mode::empty(),
        resolve,
    )?);
    if !pinned.metadata()?.is_file() {
        return Err(invalid("Not a regular file"));
    }

    let fd = format!("/proc/self/fd/{}", pinned.as_raw_fd());
    Ok(Pinned {
        directory,
        path: std_fs::read_link(&fd)?,
        file: File::open(fd)?,
    })
}

/// Check the file type before opening and again on the open descriptor.
#[cfg(target_os = "macos")]
fn pin(parent: &Path, name: &OsStr, medium: Medium) -> Result<Pinned> {
    use rustix::fs::FileType;
    use std::os::unix::ffi::OsStringExt as _;

    let (follow, lookup) = if medium == Medium::File {
        (OFlags::empty(), AtFlags::empty())
    } else {
        (OFlags::NOFOLLOW, AtFlags::SYMLINK_NOFOLLOW)
    };

    let directory = fs::open(
        &parent.canonicalize()?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let regular = |mode| FileType::from_raw_mode(mode) == FileType::RegularFile;
    if !regular(fs::statat(&directory, name, lookup)?.st_mode) {
        return Err(invalid("Not a regular file"));
    }

    let file = File::from(fs::openat(
        &directory,
        name,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC | follow,
        Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Err(invalid("Not a regular file"));
    }

    Ok(Pinned {
        directory,
        path: PathBuf::from(OsString::from_vec(fs::getpath(&file)?.into_bytes())),
        file,
    })
}

impl Source {
    pub(super) fn open(name: &[u8], medium: Medium, raw: bool) -> Result<Self> {
        let requested = path(name, medium)?;
        let name = requested
            .file_name()
            .filter(|name| requested.as_os_str().as_bytes().ends_with(name.as_bytes()))
            .ok_or_else(|| invalid("Invalid image file name"))?;
        let parent = requested
            .parent()
            .ok_or_else(|| invalid("Missing image directory"))?;
        let Pinned {
            directory,
            file,
            path: resolved,
        } = pin(parent, name, medium)?;
        let info = file.metadata()?;
        if resolved.starts_with("/sys")
            || resolved.starts_with("/proc")
            || resolved.starts_with("/dev") && !resolved.starts_with(SHM)
        {
            return Err(denied("System file"));
        }

        let basename = resolved
            .file_name()
            .ok_or_else(|| invalid("Missing file name"))?
            .as_bytes();
        let tagged = basename
            .windows(b"tty-graphics-protocol".len())
            .any(|part| part == b"tty-graphics-protocol");
        let private = info.uid() == process::geteuid().as_raw() && info.nlink() == 1;

        if raw {
            let pixels = matches!(
                resolved.extension().and_then(OsStr::to_str),
                Some("rgb" | "rgba" | "raw")
            );
            let shared = medium == Medium::Shared
                && [b"icat-".as_slice(), b"kitty-", b"kade-"]
                    .iter()
                    .any(|prefix| basename.starts_with(prefix));
            if !private || !(pixels || tagged || shared) {
                return Err(denied("Unmarked raw pixels"));
            }
        }

        let remove = match medium {
            Medium::File => None,
            Medium::Temporary | Medium::Shared if !private => {
                return Err(denied("Unsafe temporary file"));
            }
            Medium::Temporary if !tagged || !temporary(&resolved) => {
                return Err(denied("Unsafe temporary name"));
            }
            Medium::Shared if resolved.parent() != Some(Path::new(SHM)) => {
                return Err(denied("Not shared memory"));
            }
            Medium::Temporary | Medium::Shared => Some((directory, name.to_os_string())),
        };

        Ok(Self { file, remove })
    }

    pub(super) fn read(&mut self, offset: u64, size: Option<u64>) -> Result<Vec<u8>> {
        use std::io::{Read as _, Seek as _};

        let available = self
            .file
            .metadata()?
            .len()
            .checked_sub(offset)
            .ok_or_else(|| invalid("Offset outside image"))?;
        let count = size.unwrap_or(available);
        if count > available || !(1..=IMAGE_LIMIT as u64).contains(&count) {
            return Err(invalid("Invalid image size"));
        }

        self.file.seek(SeekFrom::Start(offset))?;
        let mut data = vec![0; usize::try_from(count).map_err(|_| invalid("Image too large"))?];
        self.file.read_exact(&mut data)?;

        Ok(data)
    }

    pub(super) fn finish(self) -> Result<()> {
        if let Some((dir, name)) = self.remove {
            let original = fs::fstat(&self.file)?;
            let current = fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW)?;
            if current.st_dev != original.st_dev
                || current.st_ino != original.st_ino
                || current.st_nlink != 1
                || current.st_uid != process::geteuid().as_raw()
            {
                return Err(denied("Image changed"));
            }

            fs::unlinkat(dir, name, AtFlags::empty())?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn replacement_is_neither_read_nor_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tty-graphics-protocol-object");
        fs::write(&path, b"rgb").unwrap();
        let mut file = Source::open(path.as_os_str().as_bytes(), Medium::Temporary, true).unwrap();

        fs::rename(&path, dir.path().join("old")).unwrap();
        fs::write(&path, b"other").unwrap();

        assert_eq!(file.read(0, None).unwrap(), b"rgb");
        assert_eq!(
            file.finish().unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(&path).unwrap(), b"other");
    }
}
