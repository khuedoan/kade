use super::{
    Exit, Inbox, Job, ProcessEvent, ProgramControls, Request, Requests, TerminalProcess, grid, pty,
    reader, scrollback,
};
use crate::platform;
use kade_session::terminal::Grid;
use portable_pty::CommandBuilder;
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{self, Pid, Signal, WaitId, WaitIdOptions};
use std::ffi::OsStr;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::{io, thread};
use uuid::Uuid;

pub(super) enum Child {
    Running(Pid),
    HangingUp(thread::JoinHandle<()>),
}

pub(crate) struct PendingProcess {
    process: Arc<TerminalProcess>,
    worker: Option<Box<dyn FnOnce() + Send>>,
}

impl PendingProcess {
    pub(crate) const fn process(&self) -> &Arc<TerminalProcess> {
        &self.process
    }

    pub(crate) fn publish(mut self) {
        thread::spawn(self.worker.take().expect("unpublished terminal"));
    }
}

impl Drop for PendingProcess {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.process.expire();
        }
    }
}

impl TerminalProcess {
    pub(super) fn new(
        requests: Requests,
        pid: u32,
        size: Grid,
        job: Option<Job>,
        reader_wake: UnixStream,
    ) -> Self {
        Self {
            requests,
            attachments: AtomicUsize::new(0),

            stopping: AtomicBool::new(false),
            reader_wake,
            output_ended: Arc::default(),
            child: Mutex::new(child_pid(pid).map(Child::Running)),

            finished: OnceLock::new(),
            exit: Arc::default(),
            metadata: Mutex::default(),

            job,
            wide: AtomicBool::new(grid::is_wide(size.into())),
            pid,
        }
    }

    pub(crate) fn spawn(
        command: CommandBuilder,
        controls: impl ProgramControls,
        size: Grid,
        job: Option<Job>,
        scrollback: Option<&str>,
        report: impl Fn(ProcessEvent<'_>) + Send + 'static,
        closed: impl FnOnce() + Send + 'static,
    ) -> io::Result<PendingProcess> {
        let pty = portable_pty::native_pty_system()
            .openpty(grid::measured(size))
            .map_err(io::Error::other)?;
        let reader = pty.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pty.master.take_writer().map_err(io::Error::other)?;

        let (poll, reader_wake) = reader::ReaderPoll::try_new(pty.master.as_ref())?;
        let reader_poll = Arc::new(poll);

        let term = command
            .get_env("TERM")
            .and_then(OsStr::to_str)
            .filter(|name| name.len() <= 128)
            .map(str::to_owned);
        let started = Instant::now();
        let mut child = pty.slave.spawn_command(command).map_err(io::Error::other)?;
        let pid = child.process_id().unwrap_or_default();

        let exit_poll = Arc::clone(&reader_poll);

        drop(pty.slave);

        let (incoming, output) = Inbox::new();
        let terminal = Arc::new(Self::new(incoming.requests(), pid, size, job, reader_wake));

        if let Some(text) = scrollback {
            scrollback::restore(text, &output);
        }

        let input = pty::start(
            reader,
            writer,
            output,
            terminal.requests.clone(),
            reader_poll,
        );

        // On macOS the PTY writer sends a newline and EOF on drop. Keep it open through
        // waitpid so that a cancelled child's exit cannot wait for undrained echo.
        let input_until_exit = input.clone();
        let exited = Arc::clone(&terminal);
        thread::spawn(move || {
            // Keep the group ID reserved until the last signal, even if the leader exits first.
            wait_without_reaping(pid);
            exited.release_child();
            let code = child.wait().map_or(1, |status| status.exit_code());
            drop(input_until_exit);
            let elapsed = started.elapsed();
            let writers_remain = exit_poll.writers_remain();

            drop(exited.requests.send(Request::ChildExited(Exit {
                code,
                writers_remain,
                elapsed,
            })));
        });

        let state = Arc::clone(&terminal);
        let worker = Box::new(move || {
            report(ProcessEvent::Started);
            let pane = super::Pane::new(
                pty.master,
                input,
                size,
                Uuid::new_v4().into_bytes(),
                term.as_deref(),
            );
            super::serve(pane, incoming, controls, &state, report);
            closed();
        });

        Ok(PendingProcess {
            process: terminal,
            worker: Some(worker),
        })
    }

    pub(crate) fn directory(&self) -> Option<PathBuf> {
        let live_child = self.child.lock().expect("PTY child mutex");
        live_child
            .as_ref()
            .and_then(|_| platform::directory(self.pid))
    }

    pub(super) fn owns_child(&self) -> bool {
        self.child.lock().expect("PTY child mutex").is_some()
    }

    fn release_child(&self) {
        let child = self.child.lock().expect("PTY child mutex").take();
        if let Some(Child::HangingUp(cleanup)) = child {
            cleanup.join().expect("PTY group cleanup");
            reader::wake(&self.reader_wake);
        }
    }

    pub(crate) fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);

        {
            let mut child = self.child.lock().expect("PTY child mutex");
            if let Some(Child::Running(group)) = *child {
                *child = Some(Child::HangingUp(thread::spawn(move || hang_up(group))));
            }
        }

        self.requests.wake();
    }

    pub(crate) fn expire(&self) {
        self.stop();

        if !self.output_ended.load(Ordering::Acquire) && !self.owns_child() {
            reader::wake(&self.reader_wake);
        }
    }
}

fn child_pid(pid: u32) -> Option<Pid> {
    Pid::from_raw(pid.try_into().ok()?).filter(|&pid| pid != Pid::INIT)
}

fn hang_up(group: Pid) {
    const REAP_BUDGET: Duration = Duration::from_millis(100);
    const GRACE: Duration = super::SHUTDOWN_TIMEOUT
        .checked_sub(REAP_BUDGET)
        .expect("time to reap the shell");

    if let Err(error) = process::kill_process_group(group, Signal::HUP) {
        if error != Errno::SRCH {
            tracing::error!(group = %group.as_raw_nonzero(), %error, "Cannot hang up terminal");
        }
        return;
    }

    let start = Instant::now();
    while start.elapsed() < GRACE {
        thread::sleep(Duration::from_millis(10));
        if process::test_kill_process_group(group).is_err() {
            return;
        }
    }

    if let Err(error) = process::kill_process_group(group, Signal::KILL)
        && error != Errno::SRCH
    {
        tracing::error!(group = %group.as_raw_nonzero(), %error, "Cannot stop terminal group");
    }
}

fn wait_without_reaping(pid: u32) {
    if let Some(pid) = child_pid(pid) {
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
        if let Err(error) = retry_on_intr(|| process::waitid(WaitId::Pid(pid), options)) {
            tracing::error!(pid = %pid.as_raw_nonzero(), %error, "Cannot watch terminal process");
        }
    }
}

#[test]
fn a_released_pid_cannot_supply_a_terminal_directory() -> io::Result<()> {
    use std::process::{Command, Stdio};

    let (inbox, _) = Inbox::new();
    let (wake, _) = UnixStream::pair()?;
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read line"])
        .current_dir("/")
        .stdin(Stdio::piped())
        .spawn()?;
    let terminal = TerminalProcess::new(inbox.requests(), child.id(), Grid::INITIAL, None, wake);

    let live = terminal.directory();
    terminal.release_child();
    let released = terminal.directory();
    child.wait()?;

    assert_eq!(live, Some(PathBuf::from("/")));
    assert_eq!(released, None);
    Ok(())
}
