//! Confirm the terminal process before the viewer publishes its writer.
use crate::terminal::{Attachment, Replica};
use crate::{Result, Stream};
use kade_protocol::terminal::{
    Address, AttachMode, AttachRequest, BOUND, PendingAttachment, TerminalError,
};
use kade_protocol::{ProcessRef, Rejection, frame};
use kade_transport::local::UnixStream;
use std::io;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// The binding and the first record share the opening deadline.
pub struct Opening {
    first: Vec<u8>,
    expected: Address,
}

impl Opening {
    pub(crate) fn try_new(request: AttachRequest<'_>) -> Result<Self> {
        let expected = request.address();
        let mut first = Vec::new();
        frame::write_frame(&mut first, BOUND, &request.encode())?;
        Ok(Self { first, expected })
    }

    /// Follow a terminal without asking for focus.
    ///
    /// # Errors
    /// Rejects a terminal name that exceeds the frame limit.
    pub fn watch(address: Address, name: &str) -> Result<Self> {
        Self::try_new(address.open(AttachMode::Watch, name))
    }

    /// Bytes to send with service selection.
    #[must_use]
    pub(crate) fn first(&self) -> &[u8] {
        &self.first
    }

    /// Bind a synchronous stream without waiting for terminal output.
    ///
    /// # Errors
    /// Rejects a refusal or a different process and propagates stream failures.
    pub fn bind(
        stream: &mut (impl Read + Write),
        request: AttachRequest<'_>,
    ) -> Result<ProcessRef> {
        let opening = Self::try_new(request)?;
        stream.write_all(opening.first())?;
        opening.read_binding(stream)
    }

    /// Verify the binding before giving the live stream to a terminal.
    ///
    /// # Errors
    /// Reject a missing or different process, a refusal or a truncated reply.
    pub(crate) fn confirm(&self, reader: &mut dyn Read) -> Result<PendingAttachment> {
        let process = self.read_binding(reader)?;
        Ok(PendingAttachment {
            process,
            first: frame::read_frame(reader)?,
        })
    }

    pub(crate) fn read_binding(&self, reader: &mut dyn Read) -> Result<ProcessRef> {
        let (kind, reply) = frame::read_frame(reader)?;
        if kind == BOUND {
            let address = Address::decode(&reply)?;
            self.expected.check(address)?;
            return Ok(address);
        }
        if kind != b'e' {
            return Err(TerminalError::Address.into());
        }
        Err(Rejection::decode(&reply)?.into())
    }

    /// Attach through a local socket. An idle live shell has no deadline.
    ///
    /// # Errors
    /// Fail if the handshake times out, the process changed or the host refuses it.
    pub fn unix(&self, socket: UnixStream, timeout: Duration) -> Result<Attachment> {
        let (pending, link) = self.handshake(socket, timeout, Self::confirm)?;
        Ok(Attachment { link, pending })
    }

    pub(crate) fn handshake<T>(
        &self,
        mut socket: UnixStream,
        timeout: Duration,
        accept: impl FnOnce(&Self, &mut dyn Read) -> Result<T>,
    ) -> Result<(T, Stream)> {
        let deadline = Instant::now() + timeout;
        socket.set_write_timeout(Some(timeout))?;
        socket.write_all(self.first())?;
        socket.set_write_timeout(None)?;
        let reply = accept(
            self,
            &mut Reply {
                socket: &socket,
                deadline,
            },
        )?;
        socket.set_read_timeout(None)?;
        Ok((reply, Stream::unix(socket)?))
    }
}

struct Reply<'a> {
    socket: &'a UnixStream,
    deadline: Instant,
}

impl Read for Reply<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.socket.set_read_timeout(Some(left))?;
        self.socket.read(buf)
    }
}

impl Replica<'_> {
    pub(crate) fn reconnect_request(&self) -> Result<Option<Opening>> {
        let Some(process) = self.process else {
            return Ok(None);
        };
        self.decoder
            .reconnect_request(process, self.name)
            .map(Opening::try_new)
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::{Address, Opening, frame};
    use crate::{Error, Result};
    use kade_protocol::ErrorCode;
    use std::io;

    #[test]
    fn lookup_and_bound_watch_preserve_a_host_rejection() -> Result<()> {
        let process = Address::decode(&[1; 48])?;
        let mut replies = Vec::new();
        ErrorCode::UnknownTerminal.write(&mut replies, "")?;
        for address in [Address::Lookup, Address::Bound(process)] {
            let error = Opening::watch(address, "main")?
                .confirm(&mut replies.as_slice())
                .unwrap_err();
            assert!(
                matches!(error, Error::Rejected(err) if err.code == ErrorCode::UnknownTerminal)
            );
        }
        Ok(())
    }

    #[test]
    fn opening_bytes_include_the_bound_request() -> Result<()> {
        use super::BOUND;
        let process = Address::decode(&[1; 48])?;
        let opening = Opening::watch(Address::Lookup, "main")?;
        let mut first = opening.first();
        let (kind, request) = frame::read_frame(&mut first)?;
        assert_eq!(first, b"");
        assert_eq!(kind, BOUND);
        assert_eq!(request, b"F\0main");
        let mut reply = Vec::new();
        frame::write_frame(&mut reply, BOUND, &Address::encode(process))?;
        frame::write_frame(&mut reply, b'g', &[])?;
        assert_eq!(opening.confirm(&mut reply.as_slice())?.process, process);
        Ok(())
    }

    #[test]
    fn attachment_deadline_covers_both_replies_then_clears() -> Result<()> {
        use super::BOUND;
        use kade_transport::local::UnixStream;
        use std::time::Duration;
        let process = Address::decode(&[1; 48])?;
        for replies in 0..=2 {
            let (socket, mut host) = UnixStream::pair()?;
            let probe = socket.try_clone()?;
            if replies >= 1 {
                frame::write_frame(&mut host, BOUND, &Address::encode(process))?;
            }
            if replies == 2 {
                frame::write_frame(&mut host, b'g', &[])?;
            }
            let result =
                Opening::watch(Address::Lookup, "main")?.unix(socket, Duration::from_millis(100));
            if replies == 2 {
                let attached = result?;
                assert_eq!(attached.pending.process, process);
                assert_eq!(probe.read_timeout()?, None);
                assert_eq!(probe.write_timeout()?, None);
            } else {
                let Err(error) = result else {
                    panic!("accepted an incomplete attachment")
                };
                assert!(
                    matches!(
                        &error,
                        Error::Io(cause) if matches!(cause.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
                    ),
                    "{error:#}"
                );
            }
        }
        Ok(())
    }
}
