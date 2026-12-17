//! Read the host's bounded log and keep only fields approved for display.

use super::Host;
use crate::{Error, Result, Stream, api};
use kade_protocol::BootId;
use kade_protocol::api::discovery::WorkspaceProtocol;
use kade_protocol::api::framing::write_command;
use kade_protocol::api::request::{ApiRequest, ServerRequest};
use kade_protocol::api::server::{REQUEST_LOG_LIMIT, RequestRecord};
use kade_transport::local::{self, UnixStream};
use std::io::{self, Read, Write};
use std::time::{Duration, Instant, SystemTime};

const TIMEOUT: Duration = Duration::from_secs(5);

/// The outcome recorded by the host when it completed a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    /// The operation completed successfully.
    Succeeded,
    /// The operation failed.
    Failed,
}

/// A completed operation with no request or response payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoggedRequest {
    completed: SystemTime,
    operation: Option<&'static str>,
    outcome: RequestOutcome,
}

impl LoggedRequest {
    /// Time reported by the host, with one-second precision.
    #[must_use]
    pub const fn completed(self) -> SystemTime {
        self.completed
    }

    /// A known operation name from the workspace API.
    #[must_use]
    pub const fn operation(self) -> Option<&'static str> {
        self.operation
    }

    /// The result recorded by the host.
    #[must_use]
    pub const fn outcome(self) -> RequestOutcome {
        self.outcome
    }
}

impl Host {
    /// Read completed workspace operations in host log order, oldest first.
    /// A local lookup uses the existing socket without starting a host.
    ///
    /// # Errors
    /// Reject a different host run or protocol, a transport or read timeout error,
    /// or an invalid, incomplete, or oversized reply.
    pub fn request_log(&self, epoch: BootId) -> Result<Vec<LoggedRequest>> {
        let deadline = Instant::now() + TIMEOUT;
        let command = ApiRequest::Server(ServerRequest::Logs);
        let mut reply = if let Some(client) = self.remote_client() {
            client.workspace_request_before(&command, epoch, deadline.into())?
        } else {
            let path = self.workspace_socket().ok_or(Error::HostPath)?;
            let socket =
                local::connect(path).map_err(|error| Error::Socket(path.to_path_buf(), error))?;
            let mut read = TimedSocket {
                socket: socket.try_clone()?,
                deadline,
            };
            let mut write = TimedSocket { socket, deadline };
            let info = api::probe_in_epoch(&mut read, &mut write, Some(epoch))?;
            write_command(&mut write, &command)?;
            api::WorkspaceReply {
                link: Stream::new(read, write),
                command: &command,
                host: api::RequestHost {
                    epoch: info.epoch,
                    protocol: WorkspaceProtocol::Current,
                },
            }
        };

        let mut log = Vec::new();
        while let Some(row) = reply.row::<RequestRecord>(b'm')? {
            if log.len() == REQUEST_LOG_LIMIT {
                return Err(Error::ResponseLimit);
            }
            log.push(LoggedRequest::try_from(row)?);
        }
        Ok(log)
    }
}

impl TryFrom<RequestRecord> for LoggedRequest {
    type Error = Error;

    fn try_from(row: RequestRecord) -> Result<Self> {
        let completed = SystemTime::UNIX_EPOCH
            .checked_add(Duration::from_secs(row.unix_seconds))
            .ok_or(Error::UnexpectedReply)?;
        let operation = ApiRequest::METHODS
            .iter()
            .copied()
            .find(|name| *name == row.operation);
        let outcome = if row.success {
            RequestOutcome::Succeeded
        } else {
            RequestOutcome::Failed
        };
        Ok(Self {
            completed,
            operation,
            outcome,
        })
    }
}

struct TimedSocket {
    socket: UnixStream,
    deadline: Instant,
}

impl TimedSocket {
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|time| !time.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

impl Read for TimedSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.socket.set_read_timeout(Some(self.remaining()?)) {
            // macOS can reject the new timeout after close with data still buffered.
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        self.socket.read(buf)
    }
}

impl Write for TimedSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
