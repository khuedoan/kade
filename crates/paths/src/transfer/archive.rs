//! Read a bounded archive into a new directory before publication.

#[cfg(target_os = "macos")]
use super::darwin;
use super::links::{DanglingLinks, LinkTarget, MAX_TARGET_BYTES};
use super::merge::Directory;
use super::{
    ArchivePolicy, ArchiveSize, CheckedReader, DeferredModes, LinkPolicy, MAX_PATH_BYTES,
    TAR_BLOCK, TreeUsage, at_entry, check_active, checked_entry, invalid, member_parent, padded,
};
use rustix::fs::{self as unix, Mode, OFlags};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Result, Seek as _};
use std::path;
use std::path::{Path, PathBuf};
use tar::{Archive, EntryType};

pub(super) struct Extracted {
    pub(super) directory: Directory,
    pub(super) modes: DeferredModes,
    pub(super) usage: TreeUsage,
    pub(super) dangling: DanglingLinks,
}

enum Member {
    File,
    Directory,
}

/// Extract a directory at a fresh path inside the caller's private staging directory.
/// The caller publishes it only after this method succeeds.
///
/// # Errors
/// Fails on cancellation, invalid entries, duplicate names, size limits or an incomplete archive.
pub fn unpack(file: File, root: &Path, limit: u64, canceled: impl Fn() -> bool) -> Result<()> {
    let (file, size) = checked_archive(file, limit)?;
    let absolute = path::absolute(root)?;
    let (parent, name) = checked_entry(&absolute)?;
    unpack_at(file, &parent, name, size, ArchivePolicy::Plain, canceled).map(drop)
}

pub(super) fn unpack_at(
    reader: impl Read,
    directory: &Directory,
    root: &Path,
    size: ArchiveSize,
    policy: ArchivePolicy,
    canceled: impl Fn() -> bool,
) -> Result<Extracted> {
    unix::mkdirat(directory, root, Mode::RWXU)?;
    let root = File::from(unix::openat(
        directory,
        root,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    let mut links = BTreeMap::new();
    let (modes, usage) = extract(
        reader,
        size,
        policy,
        &canceled,
        &mut links,
        |path, member| {
            let (parent, name) = member_parent(&root, path)?;
            #[cfg(target_os = "macos")]
            darwin::check_companion(&parent, name)?;
            match member {
                Member::Directory => unix::mkdirat(&parent, name, Mode::RWXU)?,
                Member::File => {
                    return super::merge::create_stage_file(&parent, name).map(Some);
                }
            }
            Ok(None)
        },
    )?;
    for (path, target) in &links {
        check_active(&canceled)?;
        let result = (|| {
            let (parent, name) = member_parent(&root, path)?;
            unix::symlinkat(target.as_c_str(), &parent, name)?;
            Ok(())
        })();
        result.map_err(|error| at_entry(path, error))?;
    }
    let dangling = if policy.links() == Some(LinkPolicy::Internal) {
        DanglingLinks::inspect(&root, links, &canceled)?
    } else {
        DanglingLinks::default()
    };
    Ok(Extracted {
        directory: root,
        modes,
        usage,
        dangling,
    })
}

fn checked_archive(mut file: File, limit: u64) -> Result<(File, ArchiveSize)> {
    let size = ArchiveSize::try_new(file.metadata()?.len(), limit)?;
    file.rewind()?;
    Ok((file, size))
}

fn check_archive_end(mut contents: io::Take<impl Read>, pending_long_name: bool) -> Result<()> {
    if pending_long_name {
        return Err(invalid("Missing entry after long folder name"));
    }
    let mut trailer = [0; TAR_BLOCK];
    contents.read_exact(&mut trailer)?;
    if trailer != [0; TAR_BLOCK] || contents.limit() != 0 {
        return Err(invalid("Invalid end of folder"));
    }
    Ok(())
}

fn extract(
    reader: impl Read,
    length: ArchiveSize,
    archive_policy: ArchivePolicy,
    canceled: &dyn Fn() -> bool,
    links: &mut BTreeMap<PathBuf, LinkTarget>,
    mut create: impl FnMut(&Path, &Member) -> Result<Option<File>>,
) -> Result<(DeferredModes, TreeUsage)> {
    let policy = archive_policy.member_metadata();
    let mut modes = DeferredModes::new(policy);
    let body_end = length.body_end();
    let mut archive = Archive::new(CheckedReader { reader, canceled }.take(length.bytes()));
    let mut usage = TreeUsage::default();
    let mut long_name = None;
    let mut long_link = None;
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        let size = entry.size();
        if padded(size)
            .and_then(|n| entry.raw_file_position().checked_add(n))
            .is_none_or(|end| end > body_end)
        {
            return Err(invalid("Incomplete folder entry"));
        }

        let kind = entry.header().entry_type();
        if kind == EntryType::GNULongName {
            read_extension(&mut entry, size, MAX_PATH_BYTES, &mut long_name)?;
            continue;
        }
        if kind == EntryType::GNULongLink && archive_policy.links().is_some() {
            read_extension(&mut entry, size, MAX_TARGET_BYTES, &mut long_link)?;
            continue;
        }

        let name = long_name.take();
        let bytes = name
            .as_deref()
            .map_or_else(|| entry.path_bytes(), Cow::Borrowed);
        let text = str::from_utf8(&bytes).map_err(|_| invalid("Invalid folder entry"))?;
        if long_link.is_some() && (kind != EntryType::Symlink || size != 0) {
            return Err(invalid("Expected a symbolic link after long target"));
        }
        if text == "." {
            if !archive_policy.preserves_directory_modes()
                || name.is_some()
                || usage.entries != 0
                || entry.header().entry_type() != EntryType::Directory
                || size != 0
            {
                return Err(invalid("Invalid folder root entry"));
            }
            modes.directories.read_root(entry.header())?;
            continue;
        }

        let path = PathBuf::from(text);
        usage.add(&path, archive_policy)?;

        if kind == EntryType::Symlink && size == 0 && archive_policy.links().is_some() {
            read_link(links, path, &entry, long_link.take().as_deref())?;
            continue;
        }
        let member = match kind {
            EntryType::Directory if size == 0 => {
                modes.directories.read_member(&path, entry.header())?;
                Member::Directory
            }
            EntryType::Regular => Member::File,
            _ => return Err(at_entry(&path, invalid("Invalid folder entry type"))),
        };
        let output = create(&path, &member).map_err(|error| at_entry(&path, error))?;
        let Some(mut output) = output else {
            continue;
        };
        let attributes = archive_policy
            .read_member(entry.header())
            .map_err(|error| at_entry(&path, error))?;
        if io::copy(&mut entry, &mut output)? != size {
            return Err(invalid("Incomplete folder entry"));
        }
        modes.finish_member(path, &output, attributes)?;
    }

    if long_link.is_some() {
        return Err(invalid("Missing entry after long symbolic link target"));
    }
    check_archive_end(archive.into_inner(), long_name.is_some())?;

    Ok((modes, usage))
}

fn read_link(
    links: &mut BTreeMap<PathBuf, LinkTarget>,
    path: PathBuf,
    entry: &tar::Entry<'_, impl Read>,
    extended: Option<&[u8]>,
) -> Result<()> {
    use std::collections::btree_map::Entry;

    let slot = match links.entry(path) {
        Entry::Vacant(slot) => slot,
        Entry::Occupied(existing) => {
            return Err(at_entry(existing.key(), invalid("Duplicate folder entry")));
        }
    };
    let bytes = extended
        .map(Cow::Borrowed)
        .or_else(|| entry.link_name_bytes())
        .ok_or_else(|| at_entry(slot.key(), invalid("Missing symbolic link target")))?;
    let target = LinkTarget::parse(&bytes).map_err(|error| at_entry(slot.key(), error))?;
    slot.insert(target);
    Ok(())
}

fn read_extension(
    reader: &mut impl Read,
    size: u64,
    limit: usize,
    pending: &mut Option<Vec<u8>>,
) -> Result<()> {
    let error = || invalid("Invalid long folder entry field");
    let length = usize::try_from(size).map_err(|_| error())?;
    if pending.is_some() || !(2..=limit + 1).contains(&length) {
        return Err(error());
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    if bytes.pop() != Some(0) || bytes.contains(&0) {
        return Err(error());
    }
    *pending = Some(bytes);
    Ok(())
}
