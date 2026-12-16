//! A shell's working directory is display metadata. Never use this value to
//! open a path or choose the start directory for another process.

use crate::{Emulator, terminal_link};
use kade_protocol::api::activity::valid_directory;

/// A decoded OSC 7 path, possibly qualified by a host name.
#[derive(PartialEq, Eq)]
pub struct Directory {
    host: Option<Box<str>>,
    path: Box<str>,
}

impl Directory {
    /// Decode an absolute path or file URI for display only.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() > terminal_link::FILE_URI_BUFFER + 255 {
            return None;
        }

        let (host, path) = if let Some(uri) = value.strip_prefix("file://") {
            let (host, path) = uri.split_at(uri.find('/')?);
            let host = match host {
                "" => None,
                name if name.eq_ignore_ascii_case("localhost") => None,
                name if valid_authority(name) => Some(name.into()),
                _ => return None,
            };

            (host, terminal_link::decode_file_path(path)?)
        } else {
            (None, value.to_owned())
        };

        valid_directory(&path).then(|| Self {
            host,
            path: path.into(),
        })
    }

    /// Return the path only when the reported host matches the terminal host.
    #[must_use]
    pub fn for_host(&self, source: Option<&str>) -> Option<&str> {
        if let Some(host) = &self.host
            && !host.eq_ignore_ascii_case(source?)
        {
            return None;
        }

        Some(&self.path)
    }
}

fn valid_authority(name: &str) -> bool {
    name.len() <= 255
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        && name.bytes().any(|b| b.is_ascii_alphanumeric())
}

impl Emulator {
    /// Return the working directory for display on the reporting host. A named
    /// file URI requires a matching host. A hostless URI uses the shell's host.
    #[must_use]
    pub fn display_directory(&self, host: Option<&str>) -> Option<&str> {
        self.directory.as_ref()?.for_host(host)
    }
}
