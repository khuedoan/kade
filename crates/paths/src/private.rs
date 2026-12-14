//! Private state files and the locks that serialize their writers.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{BufWriter, Error, ErrorKind, Read as _, Result, Write as _};
use std::path::Path;
use tempfile::NamedTempFile;

fn open(path: &Path, options: &mut OpenOptions) -> Result<File> {
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt as _;

        options.mode(0o600).custom_flags(
            (OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY)
                .bits()
                .cast_signed(),
        );
    }

    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Expected a regular file",
        ));
    }
    if !is_private(&metadata) {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "Expected a private file owned by this user",
        ));
    }

    Ok(file)
}

fn is_private(metadata: &Metadata) -> bool {
    use rustix::process;
    use std::os::unix::fs::MetadataExt as _;

    const GROUP_AND_OTHER: u32 = 0o077;
    metadata.uid() == process::getuid().as_raw() && metadata.mode() & GROUP_AND_OTHER == 0
}

/// Create a per-user directory.
///
/// # Errors
/// Rejects relative paths and links. On Unix also checks the owner and permissions.
pub fn private_directory(path: &Path) -> Result<()> {
    use std::fs::DirBuilder;

    if !path.is_absolute() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "Kade directory must be absolute",
        ));
    }
    let mut builder = DirBuilder::new();
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }

    builder.recursive(true).create(path)?;
    check_private_directory(path)?;
    Ok(())
}

/// Create a temporary directory accessible only to this account on Unix.
///
/// # Errors
/// Fails if the directory cannot be created in the selected parent.
pub fn private_tempdir_in(parent: &Path, prefix: &str) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    {
        use std::os::unix::fs::PermissionsExt as _;

        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.prefix(prefix).tempdir_in(parent)
}

/// Check an existing directory without creating it.
///
/// # Errors
/// Rejects missing directories and links. On Unix also checks the owner and permissions.
pub fn check_private_directory(path: &Path) -> Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || !is_private(&meta) {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "Expected a private directory owned by this user at {}",
                path.display()
            ),
        ));
    }
    Ok(meta)
}

/// Return the checked handle or `None` if the path does not exist.
/// On Unix, the current user must own the file and have exclusive access.
///
/// # Errors
/// Rejects symbolic links, nonregular files, invalid modes and I/O failures.
pub fn open_private(path: &Path) -> Result<Option<File>> {
    match open(path, File::options().read(true)) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Read an existing private file, including at most `limit` bytes.
///
/// # Errors
/// Returns [`ErrorKind::FileTooLarge`] if the file exceeds the limit, or the I/O failure.
pub fn read_private(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let Some(file) = open_private(path)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(ErrorKind::FileTooLarge.into());
    }
    Ok(Some(bytes))
}

/// Create a private file or open the existing file without truncating it.
///
/// # Errors
/// Fails on the same checks as [`open_private`] or if the file is not writable.
pub fn create_private(path: &Path) -> Result<File> {
    open(
        path,
        File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true),
    )
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn sync_parent(path: &Path) -> Result<()> {
    File::open(parent(path))?.sync_all()
}

/// Stage a private file in its destination directory and replace the old file atomically.
///
/// # Errors
/// A write failure leaves the original file in place. A directory sync error occurs
/// after the new file is visible.
pub fn replace_private(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&File>) -> Result<()>,
) -> Result<()> {
    replace_private_committed(path, write)?
}

/// Replace a private file and report the parent sync result after publication.
///
/// # Errors
/// The outer error leaves the original file intact. On success the new file is
/// visible, even if the inner result reports a directory sync error.
pub fn replace_private_committed(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&File>) -> Result<()>,
) -> Result<Result<()>> {
    let temp = NamedTempFile::new_in(parent(path))?;
    {
        let mut writer = BufWriter::new(temp.as_file());
        write(&mut writer)?;
        writer.flush()?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(sync_parent(path))
}

/// Install a complete private file once, creating the parent if needed.
///
/// # Errors
/// Returns [`ErrorKind::AlreadyExists`] if another writer won, or the I/O failure.
pub fn install_private(path: &Path, data: &[u8]) -> Result<()> {
    let directory = parent(path);
    fs::create_dir_all(directory)?;
    let mut temp = NamedTempFile::new_in(directory)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    sync_parent(path)
}

/// Remove a state file if present. Sync the directory on Unix.
///
/// # Errors
/// Fails if the file cannot be removed or the directory cannot be synced.
pub fn remove_state_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => sync_parent(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Keep the returned file open until the listener and its path are gone.
///
/// # Errors
/// Fails if the lock path is invalid, unavailable or already locked.
pub fn lock(path: &Path) -> Result<File> {
    let lock = create_private(path)?;
    lock.try_lock()?;
    Ok(lock)
}

/// Wait for other writers before reading or replacing a state file.
///
/// # Errors
/// Fails if the lock file cannot be opened or locked.
pub fn wait_for_lock(path: &Path) -> Result<File> {
    let lock = create_private(path)?;
    lock.lock()?;
    Ok(lock)
}
