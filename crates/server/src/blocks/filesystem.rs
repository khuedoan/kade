//! All operations use the directory handle captured at acquisition.

use super::provider::{CallContext, Provider, ServiceReply};
use crate::{Error, Result};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt as _};
use kade_paths::directories::{LIST_LIMIT, relative_path, valid_entry, valid_path};
use kade_protocol::api::block::service::{FilesystemList, FilesystemStat};
use kade_protocol::api::block::{BlockMethod, BlockStream};
use kade_protocol::filesystem::TransferLimit;
use kade_protocol::frame::{self, FRAME_LIMIT};
use kade_transport::local::UnixStream as Stream;
use std::io::Read as _;
use std::path::Path;

pub(super) struct Filesystem(Dir);

impl Filesystem {
    pub(super) fn acquire(path: &str) -> Result<Self> {
        if !valid_path(path) || !Path::new(path).is_absolute() {
            return Err(Error::Invalid("filesystem root"));
        }
        Ok(Self(Dir::open_ambient_dir(path, ambient_authority())?))
    }
}

impl Provider for Filesystem {
    fn call(&self, method: BlockMethod, _context: &CallContext<'_>) -> Result<ServiceReply> {
        match method {
            BlockMethod::Stat { path } => Ok(ServiceReply::Stat(stat(&self.0, &path)?)),
            BlockMethod::List { path } => Ok(ServiceReply::List(list(&self.0, &path)?)),
            _ => Err(Error::Invalid("block method for provider")),
        }
    }

    fn open(
        &self,
        request: BlockStream,
        stream: &mut Stream,
        closed: &flume::Receiver<()>,
    ) -> Result<()> {
        let BlockStream::Read { path } = request else {
            return Err(Error::Invalid("stream for provider"));
        };
        read(&self.0, &path, stream, closed)?;
        Ok(frame::write_frame(stream, b'x', &[])?)
    }
}

fn relative(path: &str) -> Result<&Path> {
    relative_path(path).ok_or(Error::Invalid("relative path"))
}

fn stat(root: &Dir, path: &str) -> Result<FilesystemStat> {
    let item = root.metadata(relative(path)?)?;
    Ok(FilesystemStat {
        directory: item.is_dir(),
        file: item.is_file(),
        size: item.len(),
    })
}

fn list(root: &Dir, path: &str) -> Result<FilesystemList> {
    let mut entries = root.read_dir(relative(path)?)?;
    let mut names = Vec::new();
    for entry in entries.by_ref().take(LIST_LIMIT) {
        if let Some(name) = entry?.file_name().to_str().filter(|name| valid_entry(name)) {
            names.push(name.to_owned());
        }
    }
    names.sort_unstable();
    Ok(FilesystemList {
        names,
        truncated: entries.next().transpose()?.is_some(),
    })
}

fn read(root: &Dir, path: &str, stream: &mut Stream, closed: &flume::Receiver<()>) -> Result<()> {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(libc::O_NONBLOCK);
    let mut file = root.open_with(relative(path)?, &options)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(Error::Invalid("regular file"));
    }
    if TransferLimit::File.validate(meta.len()).is_err() {
        return Err(Error::Invalid("file size (16 GiB limit)"));
    }
    frame::write_frame(stream, b'm', meta.len().to_string().as_bytes())?;
    let mut remaining = meta.len();
    let mut buf = [0; FRAME_LIMIT];
    while remaining > 0 {
        if closed.is_disconnected() {
            return Err(Error::Missing("service block"));
        }
        let count = usize::try_from(remaining.min(FRAME_LIMIT as u64))?;
        let bytes = &mut buf[..count];
        file.read_exact(bytes)?;
        frame::write_frame(stream, b'o', bytes)?;
        remaining -= bytes.len() as u64;
    }
    if file.read(&mut [0])? != 0 {
        return Err(Error::Invalid("file changed during transfer"));
    }
    Ok(())
}
