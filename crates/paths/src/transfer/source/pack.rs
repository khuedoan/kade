use super::super::{CheckedReader, at_entry, check_active, invalid};
use super::plan::{Data, Member};
use super::{ArchivePolicy, Directory, FolderSource, Opened};
use std::io::{self, Read as _, Result, Write};
use std::path::Path;
use tar::{Builder, EntryType, Header};

const LONG_NAME: &str = "long-name";
const LONG_LINK: &str = "long-link";

pub(super) fn write(
    source: &FolderSource,
    mut writer: impl Write,
    canceled: &dyn Fn() -> bool,
) -> Result<()> {
    let mut archive = Builder::new(&mut writer);
    if source.policy.preserves_directory_modes() {
        let root = Data::Directory {
            mode: Some(source.directory.mode),
            children: Vec::new(),
        };
        append_empty(&mut archive, Path::new("."), &root)?;
    }
    write_members(
        &mut archive,
        &source.directory,
        &source.entries,
        Path::new(""),
        source.policy,
        canceled,
    )?;
    archive.into_inner()?.flush()
}

fn write_members(
    archive: &mut Builder<impl Write>,
    directory: &Directory,
    entries: &[Member],
    parent: &Path,
    policy: ArchivePolicy,
    canceled: &dyn Fn() -> bool,
) -> Result<()> {
    for member in entries {
        check_active(canceled)?;
        let path = parent.join(&member.name);
        let failed = |error| at_entry(&path, error);
        let entry = Opened::child(directory, &member.name, policy).map_err(failed)?;
        match (&member.data, entry) {
            (Data::Directory { children, .. }, Opened::Directory(child)) => {
                append_empty(archive, &path, &member.data).map_err(failed)?;
                write_members(archive, &child, children, &path, policy, canceled)?;
            }
            (Data::File { identity, size, .. }, Opened::File(current, actual))
                if *identity == actual =>
            {
                if current.size < *size || (!policy.accepts_growth() && current.size != *size) {
                    return Err(failed(invalid("The selected file changed during transfer")));
                }
                let header = write_header(archive, &path, &member.data).map_err(failed)?;
                let mut reader = CheckedReader {
                    reader: current.file.take(*size),
                    canceled,
                };
                archive.append(&header, &mut reader).map_err(failed)?;
                if reader.reader.limit() != 0
                    || (!policy.accepts_growth()
                        && reader.reader.into_inner().read(&mut [0]).map_err(failed)? != 0)
                {
                    return Err(failed(invalid("The selected file changed during transfer")));
                }
            }
            (Data::Link(expected), Opened::Link(current))
                if expected.as_c_str() == current.as_c_str() =>
            {
                append_empty(archive, &path, &member.data).map_err(failed)?;
            }
            _ => {
                return Err(failed(invalid(
                    "The selected folder entry changed during transfer",
                )));
            }
        }
    }
    Ok(())
}

fn append_empty(archive: &mut Builder<impl Write>, path: &Path, data: &Data) -> Result<()> {
    let header = write_header(archive, path, data)?;
    archive.append(&header, io::empty())
}

fn write_header(archive: &mut Builder<impl Write>, path: &Path, data: &Data) -> Result<Header> {
    header(path, data, |name, kind, bytes| {
        let mut extension = Header::new_gnu();
        extension.set_entry_type(kind);
        extension.set_path(name)?;
        extension.set_size(bytes.len() as u64 + 1);
        extension.set_cksum();
        archive.append(&extension, bytes.chain(&[0][..]))
    })
}

pub(super) fn header(
    path: &Path,
    data: &Data,
    mut extend: impl FnMut(&str, EntryType, &[u8]) -> Result<()>,
) -> Result<Header> {
    let mut header = Header::new_ustar();
    if header.set_path(path).is_err() {
        let path = path
            .to_str()
            .ok_or_else(|| invalid("Invalid folder entry"))?;
        extend(LONG_NAME, EntryType::GNULongName, path.as_bytes())?;
        header = Header::new_ustar();
        header.set_path(LONG_NAME)?;
    }
    match data {
        Data::File {
            size, attributes, ..
        } => {
            header.set_entry_type(EntryType::Regular);
            header.set_size(*size);
            if let Some(attributes) = attributes {
                attributes.write_header(&mut header);
            }
        }
        Data::Directory { mode, .. } => {
            header.set_entry_type(EntryType::Directory);
            header.set_size(0);
            if let Some(mode) = mode {
                mode.write_header(&mut header);
            }
        }
        Data::Link(target) => {
            let bytes = target.as_c_str().to_bytes();
            if bytes.len() > 100 {
                extend(LONG_LINK, EntryType::GNULongLink, bytes)?;
            } else {
                header.set_link_name_literal(bytes)?;
            }
            header.set_entry_type(EntryType::Symlink);
            header.set_size(0);
        }
    }
    header.set_cksum();
    Ok(header)
}
