//! Configure local workspace streams.

#[cfg(target_os = "macos")]
use rustix::net::sockopt;
use std::io::{self, ErrorKind};
/// Prepare an accepted stream for one blocking exchange.
///
/// # Errors
/// Fails if the accepted connection cannot be configured.
pub fn accept(stream: &super::UnixStream) -> io::Result<()> {
    // macOS streams inherit the nonblocking mode of the listener.
    stream.set_nonblocking(false)?;
    // macOS holds only 8 KiB for a slow viewer. Match the Linux default.
    #[cfg(target_os = "macos")]
    {
        limit(sockopt::set_socket_send_buffer_size(stream, 208 * 1024).map_err(Into::into))?;
    }
    Ok(())
}

/// macOS rejects a new socket option once the peer has closed. Its request can still be read, and
/// nothing can block.
///
/// # Errors
/// Returns other socket errors to the caller.
pub fn limit(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if cfg!(target_os = "macos") && error.kind() == ErrorKind::InvalidInput => {
            Ok(())
        }
        result => result,
    }
}
