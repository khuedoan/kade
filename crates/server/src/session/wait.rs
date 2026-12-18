use crate::blocks::terminal::ExitStatus;
use crate::session::queries::Terminal;
use crate::{Error, Result, Server};
use kade_protocol::api::server::WaitTarget;
use kade_protocol::{ErrorCode, frame};
use kade_transport::local::UnixStream as Stream;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl Server {
    pub(crate) fn wait_for(
        &self,
        stream: &mut Stream,
        target: WaitTarget,
        timeout_ms: Option<u64>,
    ) -> Result<()> {
        let receiver = match target {
            WaitTarget::Terminal { terminal } => {
                return match self.sessions.terminal(terminal)? {
                    Terminal::Live(shell) => {
                        self.wait_for_exit(stream, &shell.exit_status(), timeout_ms)
                    }
                    Terminal::Finished(finished) => Ok(frame::write_frame(
                        stream,
                        b'x',
                        &finished.code.to_be_bytes(),
                    )?),
                };
            }
            WaitTarget::Window { id } => self.sessions.watch_window_closed(id)?,
            WaitTarget::Session { id } => self.sessions.watch_session_closed(id)?,
        };

        frame::write_frame(stream, b'h', &[])?;
        self.wait_until(stream, timeout_ms, |timeout| {
            matches!(
                receiver.recv_timeout(timeout),
                Err(flume::RecvTimeoutError::Disconnected)
            )
            .then_some(0)
        })
    }

    pub(crate) fn wait_for_exit(
        &self,
        stream: &mut Stream,
        exit: &ExitStatus,
        timeout_ms: Option<u64>,
    ) -> Result<()> {
        self.wait_until(stream, timeout_ms, |timeout| exit.wait(timeout))
    }

    fn wait_until(
        &self,
        stream: &mut Stream,
        timeout_ms: Option<u64>,
        mut poll: impl FnMut(Duration) -> Option<u32>,
    ) -> Result<()> {
        let start = Instant::now();
        let limit = timeout_ms.map(Duration::from_millis);
        let heartbeat = Duration::from_secs(1);

        while !self.stopping.load(Ordering::Relaxed) {
            let interval = limit.map_or(heartbeat, |duration| {
                duration.saturating_sub(start.elapsed()).min(heartbeat)
            });
            if let Some(code) = poll(interval) {
                return Ok(frame::write_frame(stream, b'x', &code.to_be_bytes())?);
            }

            if limit.is_some_and(|duration| start.elapsed() >= duration) {
                return Err(ErrorCode::WaitTimeout.into());
            }

            frame::write_frame(stream, b'h', &[])?;
        }

        Err(Error::WaitInterrupted)
    }
}
