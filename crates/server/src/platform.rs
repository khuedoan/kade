//! What only the operating system can tell about another process.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use kade_protocol::tunnel::Listener;
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
pub(crate) use system::{arguments, directory, executable, listeners, output, stat};

/// The longest command line that Kade inspects.
const ARGUMENT_LIMIT: usize = 65_536;
/// Bounds on one search for listening ports.
const PROCESS_LIMIT: usize = 128;

/// One moment in the life of a process. The start time tells a reused ID apart.
#[derive(Clone, Copy)]
pub(crate) struct Stat {
    pub user: u32,
    pub parent: u32,
    pub group: u32,
    pub session: u32,
    /// Device number of the controlling terminal, or zero.
    pub terminal: u64,
    /// Foreground process group of that terminal.
    pub foreground: Option<u32>,
    pub start: u64,
}

/// A process name can contain control characters. Keep the length that Linux reports.
fn label(name: &str) -> String {
    name.chars()
        .filter(|ch| !ch.is_control())
        .take(Listener::NAME_LIMIT)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::net::TcpListener;
    use std::{env, process};

    #[test]
    fn a_child_reports_its_identity_command_and_directory() -> Result<()> {
        use anyhow::Context as _;
        use std::fs;
        use std::io::Read as _;
        use std::os::unix::fs::MetadataExt as _;
        use std::os::unix::process::CommandExt as _;
        use std::process::{Command, Stdio};
        let root = tempfile::tempdir()?;
        let directory_path = root.path().canonicalize()?;
        let mut child = Command::new("/bin/sh")
            .args(["-c", "echo ready; read line", "two words", ""])
            .current_dir(&directory_path)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.as_mut().context("Missing output")?;
        stdout.read_exact(&mut [0; 6])?;

        let pid = child.id();
        let seen = stat(pid).context("Missing child")?;
        assert_eq!(seen.parent, process::id());
        assert_eq!(seen.group, pid);
        assert_eq!(seen.user, fs::metadata(root.path())?.uid());
        assert_eq!(stat(pid).map(|again| again.start), Some(seen.start));
        assert_eq!(directory(pid), Some(directory_path));
        assert_eq!(
            arguments(pid).as_deref(),
            Some(b"/bin/sh\0-c\0echo ready; read line\0two words\0\0".as_slice())
        );
        assert_eq!(output(pid), None, "a pipe is not a terminal");

        child.kill()?;
        child.wait()?;
        assert!(stat(pid).is_none());
        Ok(())
    }

    #[test]
    fn a_foreground_process_can_reopen_its_own_terminal() -> Result<()> {
        use crate::programs::Process;
        use anyhow::Context as _;
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        use std::io::Read as _;

        let pair = native_pty_system().openpty(PtySize::default())?;
        let mut command = CommandBuilder::new("/bin/sh");
        command.args(["-c", "printf ready; read line"]);
        let mut child = pair.slave.spawn_command(command)?;
        let pid = child.process_id().context("Missing child PID")?;
        pair.master.try_clone_reader()?.read_exact(&mut [0; 5])?;
        let terminal = Process::read(pid).and_then(|child| child.output());
        child.kill()?;
        child.wait()?;
        terminal.context("The foreground process must have its own terminal")?;
        Ok(())
    }

    #[test]
    fn this_process_reports_its_directory_and_listener() -> Result<()> {
        let pid = process::id();
        assert_eq!(executable(pid), Some(env::current_exe()?.canonicalize()?));
        assert_eq!(
            directory(pid).and_then(|path| path.canonicalize().ok()),
            Some(env::current_dir()?.canonicalize()?)
        );

        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        // Another test can fork a shell that holds this socket until it runs its program.
        let listens = || {
            listeners(pid).iter().any(|found| {
                found.port.get() == port && found.pid == pid && !found.process.is_empty()
            })
        };
        assert!(listens());
        drop(listener);
        assert!(!listens());
        Ok(())
    }
}
