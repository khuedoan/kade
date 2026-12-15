//! Open and accept byte streams. Callers decide who may connect and what the bytes mean.
#![forbid(unsafe_code)]

#[cfg(feature = "iroh")]
pub mod iroh;
pub mod local;
#[cfg(feature = "iroh")]
pub mod policy;
mod unix;

use std::io::{self, ErrorKind};
use std::time::Duration;
pub use unix::{ExistingSocket, ForwardSocket, SocketPath};

/// Delay before the next accept. Return `None` when the listener must stop.
#[must_use]
pub fn accept_retry(error: &io::Error) -> Option<Duration> {
    {
        use rustix::io::Errno;
        if matches!(
            Errno::from_io_error(error),
            Some(Errno::MFILE | Errno::NFILE)
        ) {
            return Some(Duration::from_millis(100));
        }
    }

    matches!(
        error.kind(),
        ErrorKind::Interrupted | ErrorKind::ConnectionAborted
    )
    .then_some(Duration::ZERO)
}
