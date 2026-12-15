use super::{at_entry, check_active, invalid, member_parent, merge};
use rustix::fs::{self, AtFlags, FileType};
use rustix::io::Errno;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) const MAX_TARGET_BYTES: usize = 4096;

// The supported Unix kernels stop path lookup before this many links.
const MAX_LINK_HOPS: usize = 64;

#[derive(Debug)]
pub(super) struct LinkTarget(CString);

impl LinkTarget {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let error = || invalid("Invalid symbolic link target");
        if bytes.is_empty() || bytes.len() > MAX_TARGET_BYTES {
            return Err(error());
        }
        CString::new(bytes).map(Self).map_err(|_| error())
    }

    pub(super) fn as_c_str(&self) -> &CStr {
        &self.0
    }

    pub(super) fn as_path(&self) -> &Path {
        Path::new(OsStr::from_bytes(self.0.to_bytes()))
    }
}

enum SourceEntry {
    Directory,
    Link(Arc<LinkTarget>),
}

#[derive(Default)]
pub(super) struct SourceLinks(BTreeMap<PathBuf, SourceEntry>);

impl SourceLinks {
    pub(super) fn directory(&mut self, path: PathBuf) {
        self.0.insert(path, SourceEntry::Directory);
    }

    pub(super) fn link(&mut self, path: PathBuf, target: Arc<LinkTarget>) -> Result<()> {
        check_relative_target(&path, &target).map_err(|error| at_entry(&path, error))?;
        self.0.insert(path, SourceEntry::Link(target));
        Ok(())
    }

    pub(super) fn check(&self, canceled: &dyn Fn() -> bool) -> Result<()> {
        for (path, entry) in &self.0 {
            check_active(canceled)?;
            if let SourceEntry::Link(target) = entry {
                self.check_target(path, target, canceled)
                    .map_err(|error| at_entry(path, error))?;
            }
        }
        Ok(())
    }

    fn check_target(
        &self,
        link: &Path,
        target: &LinkTarget,
        canceled: &dyn Fn() -> bool,
    ) -> Result<()> {
        let mut current = link.parent().ok_or_else(external_target)?.to_owned();
        let mut remaining = Vec::new();
        push_target(target.as_path(), &mut remaining)?;
        let mut hops = 1;
        while let Some(name) = remaining.pop() {
            check_active(canceled)?;
            if name == ".." {
                if !current.pop() {
                    return Err(external_target());
                }
                continue;
            }
            current.push(name);
            match self.0.get(&current) {
                Some(SourceEntry::Directory) => (),
                Some(SourceEntry::Link(target)) if hops < MAX_LINK_HOPS => {
                    current.pop();
                    hops += 1;
                    push_target(target.as_path(), &mut remaining)?;
                }
                _ => break,
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct DanglingLinks(BTreeMap<PathBuf, PathBuf>);

impl DanglingLinks {
    pub(super) fn inspect(
        root: &File,
        links: BTreeMap<PathBuf, LinkTarget>,
        canceled: &dyn Fn() -> bool,
    ) -> Result<Self> {
        for (link, target) in &links {
            check_active(canceled)?;
            check_relative_target(link, target).map_err(|error| at_entry(link, error))?;
        }

        let mut missing = BTreeMap::new();
        for (link, target) in links {
            check_active(canceled)?;
            if let Some(path) = missing_target(root, &link, &target, canceled)
                .map_err(|error| at_entry(&link, error))?
            {
                missing.entry(path).or_insert(link);
            }
        }
        Ok(Self(missing))
    }

    pub(super) fn check_merge(
        &self,
        destination: &File,
        canceled: &dyn Fn() -> bool,
    ) -> Result<()> {
        for (path, link) in &self.0 {
            check_active(canceled)?;
            let exists = match member_parent(destination, path) {
                Ok((parent, name)) => match fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(_) => true,
                    Err(Errno::NOENT) => false,
                    Err(error) => return Err(at_entry(link, error.into())),
                },
                Err(error) if error.kind() == ErrorKind::NotFound => false,
                Err(error) => return Err(at_entry(link, error)),
            };
            if exists {
                return Err(at_entry(
                    link,
                    invalid(
                        "An existing destination entry can redirect this symbolic link. Review the target before using kade cp -r --allow-external-links",
                    ),
                ));
            }
        }
        Ok(())
    }
}

fn external_target() -> Error {
    invalid(
        "Symbolic link target can leave the copied folder. Review the target before using kade cp -r --allow-external-links",
    )
}

fn check_relative_target(link: &Path, target: &LinkTarget) -> Result<()> {
    let mut depth = link.components().count() - 1;
    for component in target.as_path().components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::ParentDir if depth > 0 => depth -= 1,
            Component::CurDir => (),
            _ => return Err(external_target()),
        }
    }
    Ok(())
}

fn missing_target(
    root: &File,
    link: &Path,
    target: &LinkTarget,
    canceled: &dyn Fn() -> bool,
) -> Result<Option<PathBuf>> {
    let parent = link.parent().ok_or_else(external_target)?;
    let mut dirs: Vec<(OsString, File)> = Vec::new();
    for component in parent.components() {
        let name = component.as_os_str();
        let dir = merge::open_child(dirs.last().map_or(root, |(_, dir)| dir), name)?;
        dirs.push((name.to_owned(), dir));
    }
    let mut remaining = Vec::new();
    push_target(target.as_path(), &mut remaining)?;
    let mut hops = 1;

    while let Some(name) = remaining.pop() {
        check_active(canceled)?;
        if name == ".." {
            dirs.pop().ok_or_else(external_target)?;
            continue;
        }
        let current = dirs.last().map_or(root, |(_, dir)| dir);
        let stat = match fs::statat(current, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => {
                let mut missing: PathBuf = dirs.iter().map(|(name, _)| name).collect();
                missing.push(name);
                return Ok(Some(missing));
            }
            Err(error) => return Err(error.into()),
        };
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                let dir = merge::open_child(current, &name)?;
                dirs.push((name, dir));
            }
            FileType::Symlink if hops < MAX_LINK_HOPS => {
                hops += 1;
                let target = fs::readlinkat(current, &name, Vec::new())?;
                push_target(
                    Path::new(OsStr::from_bytes(target.to_bytes())),
                    &mut remaining,
                )?;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn push_target(target: &Path, remaining: &mut Vec<OsString>) -> Result<()> {
    if target.is_absolute() {
        return Err(external_target());
    }
    remaining.extend(
        target
            .components()
            .rev()
            .filter(|part| *part != Component::CurDir)
            .map(|part| part.as_os_str().to_owned()),
    );
    Ok(())
}
