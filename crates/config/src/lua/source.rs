//! Bounded input shared by host and desktop configuration.

use super::{Error, Result};
use std::fs::File;
use std::path::Path;

/// Maximum UTF-8 source length accepted from disk or memory.
pub const MAX_SOURCE_BYTES: usize = 128 * 1024;

/// Read a bounded UTF-8 file. A missing file returns `Ok(None)`.
///
/// # Errors
/// Returns an error for other I/O failures, invalid UTF-8 or a file over [`MAX_SOURCE_BYTES`].
pub fn read_source(path: &Path) -> Result<Option<String>> {
    use std::io::{ErrorKind, Read as _};

    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Read(path.to_owned(), error)),
    };

    let mut source = String::new();
    file.take(MAX_SOURCE_BYTES as u64 + 1)
        .read_to_string(&mut source)
        .map_err(|error| Error::Read(path.to_owned(), error))?;
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error::SourceLimit.at(path.display().to_string()));
    }

    Ok(Some(source))
}
