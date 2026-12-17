//! Restart negotiation over a machine-local socket.

use crate::host::Host;
use crate::{Error, Result, api};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::update::{Reply, Request, SOCKET, Update, build};
use kade_transport::local;
use kade_transport::local::UnixStream;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A restart offer bound to one workspace directory and server process.
#[derive(Clone, PartialEq, Eq)]
pub struct Pending {
    directory: PathBuf,
    update: Update,
}

/// Stop an idle server from a different build before the desktop connects.
/// An active server must keep running until the user confirms.
///
/// # Errors
/// Returns an error if the update socket fails or the host cannot save.
pub fn check(directory: &Path) -> Result<Option<Pending>> {
    let request = Request::Check {
        protocol: WORKSPACE_PROTOCOL,
        build: build(),
    };
    let stream = match local::connect(directory.join(SOCKET)) {
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        result => result?,
    };
    match exchange(stream, &request)? {
        Reply::Busy(update) => Ok(Some(Pending {
            directory: directory.to_owned(),
            update,
        })),
        Reply::Current | Reply::Stopped => Ok(None),
        Reply::Failed => Err(Error::UpdateSave),
        Reply::Config(_) => Err(Error::UpdateChanged),
    }
}

impl Pending {
    /// The running server cannot speak the current protocol.
    #[must_use]
    pub const fn required(&self) -> bool {
        self.update.required
    }

    /// Confirm the prompt and verify the replacement through the same local host.
    ///
    /// # Errors
    /// Rejects a changed host or process, a failed save or an incompatible replacement.
    pub fn restart(self, host: &Host) -> Result<()> {
        if !host.is_this_computer() || host.workspace_directory() != Some(&self.directory) {
            return Err(Error::UpdateChanged);
        }
        let request = Request::Confirm {
            epoch: self.update.epoch,
        };
        let stream = local::connect(self.directory.join(SOCKET))?;
        match exchange(stream, &request)? {
            Reply::Stopped => (),
            Reply::Failed => return Err(Error::UpdateSave),
            _ => return Err(Error::UpdateChanged),
        }
        let mut stream = host.control(Duration::from_secs(5))?;
        api::probe(&mut *stream.read, &mut *stream.write)?;
        Ok(())
    }
}

fn exchange(mut stream: UnixStream, request: &Request) -> Result<Reply> {
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_read_timeout(Some(Duration::from_secs(6)))?;
    stream.write_all(&serde_json::to_vec(request)?)?;
    stream.shutdown(Shutdown::Write)?;
    let mut bytes = Vec::new();
    stream.take(1024).read_to_end(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::{Error, Host, Pending, Update};
    use kade_protocol::BootId;
    use std::io;
    use std::num::NonZeroU128;
    use std::path::PathBuf;

    #[test]
    fn confirmation_cannot_move_to_another_workspace() {
        fn unexpected_start() -> io::Result<()> {
            panic!("the wrong server must not start")
        }

        let pending = Pending {
            directory: PathBuf::from("/workspace"),
            update: Update {
                epoch: BootId(NonZeroU128::MIN),
                required: true,
            },
        };
        assert!(pending.required());
        for host in [
            Host::directory(&pending.directory).unwrap(),
            Host::local(PathBuf::from("/other"), unexpected_start),
        ] {
            assert!(matches!(
                pending.clone().restart(&host),
                Err(Error::UpdateChanged)
            ));
        }
    }
}
