use super::Error;
use kade_paths::transfer::{self, merge};
use kade_protocol::filesystem::copy_path;
use std::ffi::OsStr;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use merge::{DestinationAccess, Directory};

pub(super) const GRANTED_ACCESS: DestinationAccess = DestinationAccess::OwnerOnlyWrite;
pub(super) const PRIVATE_ACCESS: DestinationAccess = DestinationAccess::Private;

pub(super) fn open_root(path: &Path, access: DestinationAccess) -> io::Result<Directory> {
    let directory = transfer::open_directory(path)?;
    access.check(&directory)?;
    Ok(directory)
}

pub(super) fn open_child(
    parent: &Directory,
    name: &OsStr,
    access: DestinationAccess,
) -> io::Result<Option<Directory>> {
    match merge::open_child(parent, name) {
        Ok(directory) => {
            access.check(&directory)?;
            Ok(Some(directory))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) use transfer::open_copy_directory as open_workspace;

pub(super) fn grant_path(path: &Path) -> io::Result<PathBuf> {
    let text = path.to_str().ok_or(ErrorKind::InvalidInput)?;
    copy_path(text).map_err(io::Error::other)?;
    Ok(path.to_owned())
}

pub(in crate::publisher::files) fn receipt(path: &Path) -> Result<String, Error> {
    path.to_str().map(str::to_owned).ok_or(Error::Encoding)
}
