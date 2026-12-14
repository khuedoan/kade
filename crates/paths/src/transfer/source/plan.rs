use super::super::links::{LinkTarget, SourceLinks};
use super::super::{
    LinkPolicy, TAR_BLOCK, TAR_END, TreeUsage, at_entry, check_active, padded, tree_names,
};
use super::{
    ArchivePolicy, ArchiveSize, Directory, FileMetadata, FolderSource, Identity, Opened,
    SourceRejection, UnixMode, pack,
};
use std::ffi::OsString;
use std::io::{Error, Result};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug)]
pub(super) struct Member {
    pub(super) name: OsString,
    pub(super) data: Data,
}

#[derive(Debug)]
pub(super) enum Data {
    File {
        identity: Identity,
        size: u64,
        attributes: Option<FileMetadata>,
    },
    Directory {
        mode: Option<UnixMode>,
        children: Vec<Member>,
    },
    Link(Arc<LinkTarget>),
}

pub(super) struct Plan<'a> {
    policy: ArchivePolicy,
    links: Option<SourceLinks>,
    usage: TreeUsage,
    limit: u64,
    remaining: u64,
    canceled: &'a dyn Fn() -> bool,
}

impl<'a> Plan<'a> {
    pub(super) fn measure(
        directory: Directory,
        limit: u64,
        policy: ArchivePolicy,
        canceled: &'a dyn Fn() -> bool,
    ) -> Result<FolderSource> {
        let mut plan = Self {
            policy,
            links: (policy.links() == Some(LinkPolicy::Internal)).then(SourceLinks::default),
            usage: TreeUsage::default(),
            limit,
            remaining: limit
                .checked_sub(TAR_END)
                .ok_or_else(|| Error::from(SourceRejection::TreeSize(limit)))?,
            canceled,
        };
        if policy.preserves_directory_modes() {
            plan.reserve(0)?;
        }
        let entries = plan.read(&directory, Path::new(""))?;
        if let Some(links) = plan.links {
            links.check(canceled)?;
        }
        Ok(FolderSource {
            directory,
            entries,
            policy,
            size: ArchiveSize::try_new(limit - plan.remaining, limit)?,
        })
    }

    fn read(&mut self, directory: &Directory, parent: &Path) -> Result<Vec<Member>> {
        let names = tree_names(&directory.file).map_err(|error| at_entry(parent, error))?;
        let mut members = Vec::new();
        for name in names {
            check_active(self.canceled)?;
            let name = name.map_err(|error| at_entry(parent, error))?;
            let path = parent.join(&name);
            let failed = |error| at_entry(&path, error);
            self.usage.add(&path, self.policy).map_err(failed)?;
            let data = match Opened::child(directory, &name, self.policy).map_err(failed)? {
                Opened::File(source, identity) => Data::File {
                    identity,
                    size: source.size,
                    attributes: source.metadata,
                },
                Opened::Directory(child) => {
                    if let Some(links) = &mut self.links {
                        links.directory(path.clone());
                    }
                    let mode = self
                        .policy
                        .preserves_directory_modes()
                        .then_some(child.mode);
                    Data::Directory {
                        mode,
                        children: self.read(&child, &path)?,
                    }
                }
                Opened::Link(target) => {
                    let target = Arc::new(target);
                    if let Some(links) = &mut self.links {
                        links.link(path.clone(), Arc::clone(&target))?;
                    }
                    Data::Link(target)
                }
                Opened::Skip => continue,
            };
            let header = pack::header(&path, &data, |_, _, bytes| {
                self.reserve(bytes.len() as u64 + 1)
            })
            .map_err(failed)?;
            self.reserve(header.size()?).map_err(failed)?;
            members.push(Member { name, data });
        }
        Ok(members)
    }

    fn reserve(&mut self, size: u64) -> Result<()> {
        self.remaining = size
            .checked_add(TAR_BLOCK as u64)
            .and_then(padded)
            .and_then(|bytes| self.remaining.checked_sub(bytes))
            .ok_or_else(|| Error::from(SourceRejection::TreeSize(self.limit)))?;
        Ok(())
    }
}
