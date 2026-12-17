use super::{Entry, Error, Part, SearchRoot, pattern_parts};
use kade_paths::transfer::{CopyIssue, open_copy_directory, resolve_copy_parent};
use kade_protocol::filesystem::{CopyPath, SelectionMode, SelectionSyntax, copy_path};
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

pub(super) use std::fs::File as Directory;

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);

pub(super) fn resolve_literal(path: &str) -> Result<String, Error> {
    let resolved = resolve_copy_parent(Path::new(path))?;
    let resolved = resolved.to_str().ok_or(Error::Pattern)?;
    Ok(copy_path(resolved)?.to_owned())
}

pub(super) fn resolve_directory(path: &str) -> Result<(Directory, String), Error> {
    let path = Path::new(path).canonicalize()?;
    let directory = open_copy_directory(&path).map_err(super::super::source_error)?;
    let path = path.to_str().ok_or(Error::Pattern)?.trim_end_matches('/');
    Ok((directory, path.to_owned()))
}

pub(super) fn scan_root<'a>(
    request: CopyPath<'a>,
    pattern: &'a str,
    syntax: SelectionSyntax,
    mode: SelectionMode,
) -> Result<SearchRoot<'a>, Error> {
    let mut parts = pattern_parts(request, &pattern[1..], syntax)?;
    let mut prefix = PathBuf::from("/");
    let mut count = 0;
    for part in &parts {
        let Part::Exact(name) = part else {
            break;
        };
        prefix.push(name);
        count += 1;
    }
    if count == parts.len() {
        return Err(Error::Pattern);
    }
    parts.drain(..count);
    if mode == SelectionMode::ResolvePrefix {
        prefix = prefix.canonicalize()?;
    }
    let directory = open_copy_directory(&prefix).map_err(|error| {
        if matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ) && CopyIssue::find(&error).is_none()
        {
            Error::NoMatches
        } else {
            super::super::source_error(error)
        }
    })?;
    let name = prefix.to_str().ok_or(Error::Pattern)?.trim_end_matches('/');
    Ok(SearchRoot {
        directory,
        path: name.to_owned(),
        parts,
    })
}

pub(super) fn names(
    directory: &Directory,
) -> io::Result<impl Iterator<Item = io::Result<OsString>>> {
    use std::os::unix::ffi::OsStrExt as _;

    Ok(Dir::read_from(directory)?.map(|entry| {
        let entry = entry?;
        Ok(OsStr::from_bytes(entry.file_name().to_bytes()).to_owned())
    }))
}

pub(super) fn entry(directory: &Directory, name: &str) -> io::Result<Option<Entry>> {
    let metadata = match fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Ok(Some(match FileType::from_raw_mode(metadata.st_mode) {
        FileType::RegularFile => Entry::File,
        FileType::Directory => Entry::Directory,
        FileType::Symlink => Entry::Link,
        _ => Entry::Other,
    }))
}

pub(super) fn directory(parent: &Directory, name: &str) -> io::Result<Directory> {
    Ok(Directory::from(fs::openat(
        parent,
        name,
        DIRECTORY_FLAGS,
        Mode::empty(),
    )?))
}
