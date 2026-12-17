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

#[cfg(test)]
mod tests {
    use super::{BootId, Duration, Error, Host, REQUEST_LOG_LIMIT};
    use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
    use kade_protocol::api::error::WorkspaceError;
    use kade_protocol::api::framing::{COMMAND, PROBE};
    use kade_protocol::frame;
    use serde_json::json;
    use std::io::Read as _;
    use std::num::NonZeroU128;
    use std::os::unix::net::UnixListener;
    use std::thread;

    #[test]
    fn request_log_rejects_incomplete_oversized_and_other_run_replies() -> anyhow::Result<()> {
        let first = BootId(NonZeroU128::MIN);
        let second = BootId(NonZeroU128::MAX);
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("tty.sock");
        let listener = UnixListener::bind(&socket)?;
        let host = Host::socket(socket)?;

        thread::scope(|scope| -> anyhow::Result<()> {
            let serve = scope.spawn(|| -> anyhow::Result<()> {
                for (epoch, row_count) in [(first, 1), (first, REQUEST_LOG_LIMIT + 1), (second, 0)]
                {
                    let (mut stream, _) = listener.accept()?;
                    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                    assert_eq!(
                        frame::read_frame(&mut stream)?.0,
                        PROBE,
                        "Start with discovery"
                    );
                    let info = json!({
                        "protocol": WORKSPACE_PROTOCOL, "epoch": epoch,
                        "host_build": {"version": "test"}
                    });
                    frame::write_frame(&mut stream, PROBE, &serde_json::to_vec(&info)?)?;
                    if row_count == 0 {
                        assert_eq!(
                            stream.read(&mut [0])?,
                            0,
                            "Command reached another host run"
                        );
                        continue;
                    }

                    assert_eq!(
                        frame::read_frame(&mut stream)?.0,
                        COMMAND,
                        "Send the log request"
                    );
                    let row = br#"{"operation":"server.status","unix_seconds":2,"success":true}"#;
                    for _ in 0..row_count {
                        frame::write_frame(&mut stream, b'm', row)?;
                    }
                }
                Ok(())
            });

            let partial = host.request_log(first);
            let large = host.request_log(first);
            let other = host.request_log(first);
            serve.join().expect("fixture thread")?;

            assert!(matches!(partial, Err(Error::Io(_))), "{partial:?}");
            assert!(matches!(large, Err(Error::ResponseLimit)), "{large:?}");
            assert!(
                matches!(other, Err(Error::Workspace(WorkspaceError::Restarted))),
                "{other:?}"
            );
            Ok(())
        })
    }
}
