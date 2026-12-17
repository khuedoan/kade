use super::Host;
use crate::files::FileError;
use crate::{Error, Result};
use kade_paths::directories;
use kade_protocol::ProcessRef;

use kade_protocol::api::request::{ApiRequest, FilesystemRequest};
use kade_protocol::filesystem::{MAX_FILE_CANDIDATES, MAX_MEDIA_PREVIEW_BYTES, host_path};
use std::io::Read as _;
use std::path::Path;
use std::pin::pin;
use std::result;
use std::task::{Context, Waker};

impl Host {
    /// Check an absolute path using the filesystem of the host that will open it.
    #[must_use]
    pub fn absolute_path(&self, path: &str) -> bool {
        if self.is_remote() {
            host_path(path).is_ok()
        } else {
            directories::valid_path(path) && Path::new(path).is_absolute()
        }
    }

    /// Read a bounded preview from the machine that owns the file.
    ///
    /// # Errors
    /// Reject invalid paths, large files, canceled transfers and incomplete reads.
    pub fn read_preview(
        &self,
        path: &str,
        progress: impl FnMut(u64, u64),
        cancel: impl Future<Output = ()>,
    ) -> result::Result<Vec<u8>, FileError> {
        let mut cancel = pin!(cancel);
        let _permit = self
            .recovery()
            .preview(|| {
                cancel
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            })
            .ok_or(FileError::Canceled("Preview"))?;
        if let Some(client) = self.remote_client() {
            return client.preview_file(path, progress, cancel);
        }

        let (mut file, length) =
            directories::open_preview(path, MAX_MEDIA_PREVIEW_BYTES).map_err(Error::from)?;
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    /// Resolve paths in display order. The flag marks a candidate under the pointer.
    /// A missing file leaves its position empty.
    ///
    /// # Errors
    /// Reject duplicate, out-of-range or invalid host results and canceled searches.
    pub fn resolve_files<'a>(
        &self,
        process: ProcessRef,
        candidates: impl Iterator<Item = (&'a str, bool)>,
        canceled: impl Fn() -> bool,
    ) -> Result<Vec<Option<String>>> {
        let mut resolved = Vec::new();
        let mut candidates = candidates.peekable();
        while candidates.peek().is_some() {
            let mut indices = Vec::new();
            let mut paths = Vec::<String>::new();
            let mut pointed = None;
            for (path, under_pointer) in candidates.by_ref().take(MAX_FILE_CANDIDATES) {
                if canceled() {
                    return Err(Error::Canceled("Preview"));
                }
                let index = resolved.len();
                resolved.push(None);
                if !directories::valid_path(path) {
                    continue;
                }
                if under_pointer && pointed.is_none_or(|i: usize| path.len() < paths[i].len()) {
                    pointed = Some(paths.len());
                }
                indices.push(index);
                paths.push(path.to_owned());
            }
            if paths.is_empty() {
                continue;
            }
            let command = ApiRequest::Filesystem(FilesystemRequest::Resolve {
                terminal: process,
                paths,
                pointed,
            });
            let mut reply = self.workspace_request(&command)?;
            while let Some((index, path)) = reply.row::<(usize, String)>(b'm')? {
                if canceled() {
                    return Err(Error::Canceled("Preview"));
                }
                let index = *indices.get(index).ok_or(Error::UnexpectedReply)?;
                let entry = &mut resolved[index];
                if entry.is_some() || !self.absolute_path(&path) {
                    return Err(Error::UnexpectedReply);
                }
                *entry = Some(path);
            }
        }
        Ok(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future;

    #[test]
    fn a_canceled_preview_never_opens_the_file() {
        let host = Host::local("test".into(), || unreachable!());
        assert!(matches!(
            host.read_preview("/does/not/exist", |_, _| unreachable!(), future::ready(())),
            Err(FileError::Canceled("Preview"))
        ));
    }
}
