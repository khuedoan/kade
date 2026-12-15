use super::super::conflict;
use super::{
    Directory, LinkState, PublishedEntries, TreeEntry, check_name, create_child, entry,
    unsupported_entry,
};
#[cfg(target_os = "macos")]
use crate::transfer::darwin;
use rustix::fs::{self, AtFlags, FileType};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt as _;

#[cfg(test)]
mod tests;

pub(super) fn publish(
    from: &Directory,
    name: &OsStr,
    to: &Directory,
    target: &OsStr,
    published: &mut PublishedEntries,
) -> io::Result<()> {
    let source = fs::statat(from, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let kind = FileType::from_raw_mode(source.st_mode);
    #[cfg(target_os = "linux")]
    if matches!(kind, FileType::RegularFile | FileType::Symlink) {
        use rustix::io::Errno;
        match fs::linkat(from, name, to, target, AtFlags::empty()) {
            Ok(()) => {
                *published += PublishedEntries(1);
                return super::unlink_if_present(from, name, AtFlags::empty());
            }
            Err(Errno::NOTSUP | Errno::NOSYS) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let claim = Claim::create(to, target, kind)?;
    claim.rename_from(from, name)?;
    *published += PublishedEntries(1);
    Ok(())
}

struct Claim<'a> {
    parent: &'a Directory,
    name: &'a OsStr,
    entry: Placeholder,
}

enum Placeholder {
    Directory(Directory),
    Link(LinkState),
}

fn reserve_file_name(parent: &Directory, name: &OsStr) -> io::Result<LinkState> {
    fs::symlinkat(name, parent, name)?;
    let TreeEntry::Link(link) = entry(parent, name)? else {
        return Err(conflict());
    };
    if link.target.as_bytes() != name.as_bytes() {
        return Err(conflict());
    }
    Ok(link)
}

impl<'a> Claim<'a> {
    fn create(parent: &'a Directory, name: &'a OsStr, kind: FileType) -> io::Result<Self> {
        let entry = match kind {
            FileType::Directory => Placeholder::Directory(create_child(parent, name)?),
            FileType::RegularFile | FileType::Symlink => {
                Placeholder::Link(reserve_file_name(parent, name)?)
            }
            _ => return Err(unsupported_entry()),
        };
        Ok(Self {
            parent,
            name,
            entry,
        })
    }

    fn check(&self) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        darwin::check_companion(self.parent, self.name)?;
        match &self.entry {
            Placeholder::Directory(dir) => check_name(self.parent, self.name, &fs::fstat(dir)?),
            Placeholder::Link(link) => link.check(self.parent, self.name),
        }
    }

    fn rename_from(self, from: &Directory, name: &OsStr) -> io::Result<()> {
        self.check()?;
        if let Err(error) = fs::renameat(from, name, self.parent, self.name) {
            self.check()?;
            let flags = match self.entry {
                Placeholder::Directory(_) => AtFlags::REMOVEDIR,
                Placeholder::Link(_) => AtFlags::empty(),
            };
            fs::unlinkat(self.parent, self.name, flags)?;
            return Err(error.into());
        }
        Ok(())
    }
}
