use super::{Identity, PublishedEntries, Rename, TreeEntry};
#[cfg(target_os = "macos")]
use crate::transfer::darwin;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use rustix::path::Arg;
use rustix::process::geteuid;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, ErrorKind};
use std::os::fd::AsFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::Arc;

mod exclusive;
#[cfg(target_os = "linux")]
mod mount;

/// An open directory handle.
pub type Directory = File;

pub(super) fn available_bytes(dir: &Directory) -> Option<u64> {
    let stats = fs::fstatvfs(dir).ok()?;
    if stats.f_blocks == 0 || stats.f_frsize == 0 {
        return None;
    }
    stats.f_bavail.checked_mul(stats.f_frsize)
}

pub(super) fn names(dir: &Directory) -> io::Result<impl Iterator<Item = io::Result<OsString>>> {
    Ok(Dir::read_from(dir)?.map(|entry| {
        let entry = entry?;
        Ok(OsStr::from_bytes(entry.file_name().to_bytes()).to_owned())
    }))
}

pub(super) fn entry(dir: &Directory, name: &OsStr) -> io::Result<TreeEntry> {
    let stat = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let kind = FileType::from_raw_mode(stat.st_mode);
    if kind == FileType::Symlink {
        return Ok(TreeEntry::Link(LinkState::read(dir, name, &stat)?));
    }
    let file = super::super::open_ordinary(dir.as_fd(), Path::new(name), kind)?;
    let metadata = file.metadata()?;
    if metadata.is_dir() {
        return Ok(TreeEntry::Directory(file));
    }
    if metadata.is_file() {
        return Ok(TreeEntry::File(file));
    }
    Err(unsupported_entry())
}

pub(super) fn unsupported_entry() -> io::Error {
    io::Error::new(
        ErrorKind::AlreadyExists,
        "Expected an ordinary file or directory",
    )
}

pub(super) struct LinkState {
    target: CString,
    stat: Box<fs::Stat>,
}

impl LinkState {
    fn read(dir: &Directory, name: &OsStr, stat: &fs::Stat) -> io::Result<Self> {
        if stat.st_uid != geteuid().as_raw() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let target = fs::readlinkat(dir, name, Vec::new())?;
        let current = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !same_link(stat, &current) {
            return Err(super::conflict());
        }
        Ok(Self {
            target,
            stat: Box::new(current),
        })
    }

    pub(super) fn has_target(&self, other: &Self) -> bool {
        self.target == other.target
    }

    pub(super) fn check(&self, directory: &Directory, name: &OsStr) -> io::Result<()> {
        let stat = fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !same_link(&self.stat, &stat) || !self.has_target(&Self::read(directory, name, &stat)?) {
            return Err(super::conflict());
        }
        Ok(())
    }
}

fn same_link(expected: &fs::Stat, current: &fs::Stat) -> bool {
    FileType::from_raw_mode(current.st_mode) == FileType::Symlink
        && expected.st_dev == current.st_dev
        && expected.st_ino == current.st_ino
        && expected.st_ctime == current.st_ctime
        && expected.st_ctime_nsec == current.st_ctime_nsec
        && expected.st_uid == current.st_uid
}

pub(super) fn existing(
    directory: &Directory,
    name: &OsStr,
) -> io::Result<Option<super::EntryType>> {
    match fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile if stat.st_nlink == 1 || stat.st_mode & 0o222 != 0 => {
                Ok(Some(super::EntryType::File))
            }
            FileType::Directory => Ok(Some(super::EntryType::Directory)),
            _ => Err(super::conflict()),
        },
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn identity(file: &File) -> io::Result<Identity> {
    Ok(Identity::of(&file.metadata()?))
}

pub(super) fn publish(
    from: &Directory,
    name: &OsStr,
    to: &Directory,
    target: &OsStr,
    rename: Rename<'_>,
) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    darwin::check_companion(to, target)?;
    let Rename::Create {
        published,
        directory,
    } = rename
    else {
        fs::renameat(from, name, to, target)?;
        return Ok(());
    };
    publish_new(from, name, to, target, published)?;
    if let Some((mode, directory)) = directory {
        mode.apply(directory)?;
    }
    Ok(())
}

pub(super) fn create_child(parent: &Directory, name: &OsStr) -> io::Result<Directory> {
    fs::mkdirat(parent, name, Mode::RWXU)?;
    open_child(parent, name)
}

fn publish_new(
    from: &Directory,
    name: &OsStr,
    to: &Directory,
    target: &OsStr,
    published: &mut PublishedEntries,
) -> io::Result<()> {
    match fs::renameat_with(from, name, to, target, fs::RenameFlags::NOREPLACE) {
        #[cfg(target_vendor = "apple")]
        Err(Errno::NOTSUP) => return exclusive::publish(from, name, to, target, published),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        Err(Errno::INVAL | Errno::NOTSUP | Errno::NOSYS) => {
            return exclusive::publish(from, name, to, target, published);
        }
        other => other?,
    }
    *published += PublishedEntries(1);
    Ok(())
}

/// Open one child directory without following links.
///
/// # Errors
/// The name must refer to an ordinary directory.
pub fn open_child(parent: &Directory, name: &OsStr) -> io::Result<Directory> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    Ok(fs::openat(parent, name, flags, Mode::empty())?.into())
}

pub(super) fn open_stage_for_recovery(parent: &Directory, name: &OsStr) -> io::Result<Directory> {
    let stage = open_child(parent, name)?;
    check_temporary(parent, &stage, &fs::fstat(&stage)?)?;
    Ok(stage)
}

pub(in crate::transfer) fn create_stage_file(
    directory: &Directory,
    name: impl Arg,
) -> io::Result<File> {
    let flags = OFlags::RDWR | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    let file = File::from(fs::openat(directory, name, flags, Mode::RUSR | Mode::WUSR)?);
    check_temporary(directory, &file, &fs::fstat(&file)?)?;
    Ok(file)
}

pub(super) fn open_stage_marker(directory: &Directory, name: &str) -> io::Result<File> {
    let named = fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(named.st_mode) != FileType::RegularFile {
        return Err(ErrorKind::InvalidInput.into());
    }
    let flags =
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::NOCTTY;
    let file = File::from(fs::openat(directory, name, flags, Mode::empty())?);
    let opened = fs::fstat(&file)?;
    if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile
        || (opened.st_dev, opened.st_ino) != (named.st_dev, named.st_ino)
        || opened.st_nlink != 1
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    check_temporary(directory, &file, &opened)?;
    Ok(file)
}

pub(super) fn remove_stage(
    parent: &Directory,
    name: &OsStr,
    stage: &Directory,
    lease: Option<File>,
) -> io::Result<()> {
    let marker = super::recovery::MARKER;
    let opened = fs::fstat(stage)?;
    check_name(parent, name, &opened)?;
    clear_directory(stage, &opened, Some(marker))?;
    drop(lease);
    unlink_if_present(stage, marker, AtFlags::empty())?;
    check_name(parent, name, &opened)?;
    fs::unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    Ok(())
}

fn check_name(parent: &Directory, name: &OsStr, opened: &fs::Stat) -> io::Result<()> {
    let named = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if (opened.st_dev, opened.st_ino) != (named.st_dev, named.st_ino) {
        return Err(super::conflict());
    }
    Ok(())
}

fn check_temporary(parent: &File, entry: &File, opened: &fs::Stat) -> io::Result<()> {
    if opened.st_uid != geteuid().as_raw() {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "The volume assigns temporary files to another account. Choose a folder where you own new files",
        ));
    }
    if opened.st_mode & 0o022 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "Other accounts can write to temporary files. Choose a folder or mount with owner-only write access",
        ));
    }
    if !Mode::from_raw_mode(opened.st_mode).intersects(Mode::RWXG | Mode::RWXO) {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if mount::allows_fixed_mode(parent, entry, opened)? {
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (parent, entry);
    Err(io::Error::new(
        ErrorKind::PermissionDenied,
        "The volume cannot limit access to temporary files. Choose a private folder or mount",
    ))
}

pub(super) struct Scratch {
    parent: Arc<File>,
    name: OsString,
    directory: File,
}

impl Scratch {
    pub(super) fn name(&self) -> &OsStr {
        &self.name
    }

    pub(super) fn payload(&self, name: &str) -> io::Result<File> {
        create_stage_file(&self.directory, name)
    }

    pub(super) fn create(parent: &Arc<File>, name: &OsStr) -> io::Result<Self> {
        fs::mkdirat(&**parent, name, Mode::RWXU)?;
        let directory = open_child(parent, name)?;
        let opened = fs::fstat(&directory)?;
        if let Err(error) = check_temporary(parent, &directory, &opened) {
            if opened.st_uid == geteuid().as_raw() {
                check_name(parent, name, &opened)?;
                unlink_if_present(parent, name, AtFlags::REMOVEDIR)?;
            }
            return Err(error);
        }
        Ok(Self {
            parent: Arc::clone(parent),
            name: name.to_owned(),
            directory,
        })
    }

    #[must_use]
    pub(super) const fn directory(&self) -> &File {
        &self.directory
    }

    pub(super) fn remove_stage(&self, lease: Option<File>) -> io::Result<()> {
        remove_stage(&self.parent, &self.name, &self.directory, lease)
    }
}

fn clear_directory(directory: &File, stage: &fs::Stat, marker: Option<&str>) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let names = darwin::Names::new(directory.as_fd());
    for entry in Dir::read_from(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        #[cfg(target_os = "macos")]
        let stored = names.stored(name);
        #[cfg(target_os = "macos")]
        let name = stored.as_ref();
        if matches!(name.to_bytes(), b"." | b"..")
            || marker.is_some_and(|marker| marker.as_bytes() == name.to_bytes())
        {
            continue;
        }
        let metadata = match fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(Errno::NOENT) => continue,
            Err(error) => return Err(error.into()),
        };
        let flags = if FileType::from_raw_mode(metadata.st_mode) == FileType::Directory {
            if metadata.st_dev != stage.st_dev || metadata.st_uid != geteuid().as_raw() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            if !Mode::from_raw_mode(metadata.st_mode).contains(Mode::RWXU) {
                make_removable(directory, name, &metadata)?;
            }
            let child = open_child(directory, OsStr::from_bytes(name.to_bytes()))?;
            let opened = fs::fstat(&child)?;
            if (metadata.st_dev, metadata.st_ino) != (opened.st_dev, opened.st_ino) {
                return Err(super::conflict());
            }
            clear_directory(&child, stage, None)?;
            check_name(directory, OsStr::from_bytes(name.to_bytes()), &opened)?;
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        unlink_if_present(directory, name, flags)?;
    }
    Ok(())
}

fn unlink_if_present(directory: &File, name: impl Arg, flags: AtFlags) -> io::Result<()> {
    match fs::unlinkat(directory, name, flags) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn make_removable(directory: &File, name: &CStr, expected: &fs::Stat) -> io::Result<()> {
    let child_name = OsStr::from_bytes(name.to_bytes());
    if let Ok(child) = open_child(directory, child_name) {
        let opened = fs::fstat(&child)?;
        if (expected.st_dev, expected.st_ino) != (opened.st_dev, opened.st_ino) {
            return Err(super::conflict());
        }
        fs::fchmod(child, Mode::RWXU)?;
        return Ok(());
    }
    check_name(directory, child_name, expected)?;
    #[cfg(not(target_os = "linux"))]
    fs::chmodat(directory, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd as _;

        #[expect(
            unsafe_code,
            reason = "The rustix Linux backend rejects the no-follow flag"
        )]
        // SAFETY: The directory descriptor and the name stay live for this call.
        let result = unsafe {
            libc::fchmodat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::S_IRWXU,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
