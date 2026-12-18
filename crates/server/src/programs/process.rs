//! Process identity shared by signed hooks and foreground restart rules.

use crate::platform;
use kade_protocol::api::activity::ForegroundProcess;
use rustix::process;
use std::fs::File;
use std::os::unix::fs::MetadataExt as _;

/// A running process owned by this user.
pub struct Process {
    /// Process ID.
    pub pid: u32,
    /// Parent process ID.
    pub parent: u32,
    /// Process group ID.
    pub group: u32,
    /// Foreground group of its terminal, if it has one.
    pub foreground: Option<u32>,
    session: u32,
    terminal: u64,
    start: u64,
}

impl Process {
    /// Read a process. Return `None` if it ended or belongs to another user.
    #[must_use]
    pub fn read(pid: u32) -> Option<Self> {
        let stat = platform::stat(pid)?;
        (stat.user == process::getuid().as_raw()).then_some(Self {
            pid,
            parent: stat.parent,
            group: stat.group,
            foreground: stat.foreground,
            session: stat.session,
            terminal: stat.terminal,
            start: stat.start,
        })
    }

    /// Read the current foreground group leader without reading command-line arguments.
    pub(crate) fn foreground_process(shell: u32) -> Option<ForegroundProcess> {
        use kade_protocol::terminal::display_title;

        let root = Self::read(shell)?;
        let pid = root.foreground?;
        let group = Self::read(pid)?;
        if root.terminal == 0
            || group.terminal != root.terminal
            || group.group != pid
            || group.session != root.session
        {
            return None;
        }

        let name = display_title(platform::executable(pid)?.file_name()?.to_str()?)?;
        (Self::read(shell)?.foreground == Some(pid) && stamp(pid, root.session)? == group.start)
            .then_some(ForegroundProcess {
                pid: pid.try_into().ok()?,
                start: group.start,
                name,
            })
    }

    /// The NUL-separated command line, up to 64 KiB.
    #[must_use]
    pub fn arguments(&self) -> Option<Vec<u8>> {
        platform::arguments(self.pid)
    }

    /// Open the terminal of a foreground process. Claude can detach its hooks from the
    /// terminal. Never return a redirected file or a pipe.
    #[must_use]
    pub fn output(&self) -> Option<File> {
        use rustix::fs::OFlags;
        use std::io::IsTerminal as _;
        use std::os::unix::fs::OpenOptionsExt as _;

        if self.terminal == 0 || self.foreground != Some(self.group) {
            return None;
        }

        let terminal = File::options()
            .write(true)
            .custom_flags((OFlags::NOCTTY | OFlags::NOFOLLOW).bits().cast_signed())
            .open(platform::output(self.pid)?)
            .ok()?;

        (terminal.is_terminal()
            && terminal.metadata().ok()?.rdev() == self.terminal
            && stamp(self.pid, self.session)? == self.start)
            .then_some(terminal)
    }
}

pub(super) fn stamp(pid: u32, session: u32) -> Option<u64> {
    let process = Process::read(pid)?;
    (process.session == session && process.terminal != 0).then_some(process.start)
}
