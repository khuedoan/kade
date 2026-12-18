//! Run one finite request and reap the provider on every return path.

use super::MAX_FRAME;
use crate::blocks::provider::CallContext;
use crate::{Error, Result};
use async_io::{Async, Timer, block_on};
use futures_lite::future::{or, try_zip};
use futures_lite::io::{AsyncReadExt as _, AsyncWriteExt as _};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::io;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_millis(20);

pub(super) fn run(path: &Path, input: &[u8], context: &CallContext<'_>) -> Result<Vec<u8>> {
    check_active(context)?;
    let timer = Timer::after(DEADLINE);
    let (stdin, child_in) = UnixStream::pair()?;
    let (stdout, child_out) = UnixStream::pair()?;
    let stdin = Async::new(stdin)?;
    let stdout = Async::new(stdout)?;
    let mut child = Running::spawn(path, child_in.into(), child_out.into())?;

    let output = block_on(or(
        async {
            let send = async {
                (&stdin).write_all(input).await?;
                stdin.get_ref().shutdown(Shutdown::Write)
            };
            let receive = async {
                let mut output = Vec::new();
                (&stdout)
                    .take((MAX_FRAME + 1) as u64)
                    .read_to_end(&mut output)
                    .await?;
                if output.len() > MAX_FRAME {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Provider reply exceeds 16 KiB",
                    ));
                }
                Ok(output)
            };
            let ((), output) = try_zip(send, receive).await?;
            child.exited().await?;
            Ok(output)
        },
        or(
            async {
                timer.await;
                Err(Error::Conflict("Provider call timed out"))
            },
            async {
                loop {
                    check_active(context)?;
                    Timer::after(CHECK_INTERVAL).await;
                }
            },
        ),
    ))?;

    if !child.finish()?.success() {
        return Err(Error::Conflict("Provider executable failed"));
    }
    check_active(context)?;
    Ok(output)
}

fn check_active(context: &CallContext<'_>) -> Result<()> {
    if context.stopping.load(Ordering::Relaxed) {
        return Err(Error::Stopping);
    }
    if context.closed.is_disconnected() {
        return Err(Error::Missing("service block"));
    }

    poll_finite_request(context.client)
}

fn poll_finite_request(client: &UnixStream) -> Result<()> {
    let mut socket = [PollFd::new(client, PollFlags::IN)];
    let ready =
        retry_on_intr(|| poll(&mut socket, Some(&Timespec::default()))).map_err(io::Error::from)?;
    if ready > 0 {
        return Err(Error::Conflict(
            "Provider caller disconnected or sent extra input",
        ));
    }
    Ok(())
}

struct Running {
    child: Option<Child>,
    pid: Pid,
}

impl Running {
    fn spawn(path: &Path, stdin: OwnedFd, stdout: OwnedFd) -> Result<Self> {
        let child = Command::new(path)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let pid = Pid::from_child(&child);
        Ok(Self {
            child: Some(child),
            pid,
        })
    }

    async fn exited(&self) -> io::Result<()> {
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        loop {
            if retry_on_intr(|| waitid(WaitId::Pid(self.pid), options))?.is_some() {
                return Ok(());
            }
            Timer::after(CHECK_INTERVAL).await;
        }
    }

    fn finish(&mut self) -> io::Result<ExitStatus> {
        let mut child = self.child.take().expect("provider child");
        // Keep the leader unreaped until the group is killed so its ID cannot be reused.
        if let Err(error) = kill_process_group(self.pid, Signal::KILL)
            && error != Errno::SRCH
        {
            tracing::debug!(%error, "Provider group signal failed");
            drop(child.kill());
        }
        child.wait()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.child.is_some()
            && let Err(error) = self.finish()
        {
            tracing::warn!(kind = ?error.kind(), "Cannot reap provider executable");
        }
    }
}
