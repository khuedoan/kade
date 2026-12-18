//! Sample the host account's login PATH once per settings generation.

use async_io::{Async, Timer, block_on};
use futures_lite::future::or;
use futures_lite::io::AsyncReadExt as _;
use portable_pty::CommandBuilder;
use rustix::io::retry_on_intr;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Component, Path};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use std::{env, iter};

const DEADLINE: Duration = Duration::from_secs(2);
const MAX_OUTPUT: u64 = 64 * 1024;
const MARKER: &[u8] = b"kade-login-path\0";

#[derive(Default)]
pub(crate) struct LoginEnvironment {
    generation: Mutex<Arc<OnceLock<Option<LoginPath>>>>,
}

struct LoginPath(OsString);

pub(crate) struct PathLookup<'a>(&'a str);

impl LoginEnvironment {
    pub(crate) fn search_paths(&self) -> impl Iterator<Item = OsString> {
        env::var_os("PATH")
            .into_iter()
            .chain(iter::once_with(|| self.path()).flatten())
    }

    fn path(&self) -> Option<OsString> {
        let generation = Arc::clone(&self.generation.lock().expect("login PATH generation"));
        let path = generation.get_or_init(|| LoginPath::load().ok()).as_ref()?;
        Some(path.0.clone())
    }

    pub(crate) fn apply<'a>(
        &self,
        command: &mut CommandBuilder,
        executable: &'a str,
    ) -> Option<PathLookup<'a>> {
        command.env("PATH", self.path()?);
        matches!(
            Path::new(executable).components().next(),
            Some(Component::Normal(_))
        )
        .then_some(PathLookup(executable))
    }

    pub(crate) fn invalidate(&self) {
        *self.generation.lock().expect("login PATH generation") = Arc::default();
    }
}

impl PathLookup<'_> {
    pub(crate) fn redact(&self, error: io::Error) -> io::Error {
        // portable-pty's lookup error can include every directory in PATH.
        if error.kind() == ErrorKind::Other {
            let Self(executable) = self;
            return io::Error::other(format!("Unable to spawn {executable} from PATH"));
        }
        error
    }
}

impl LoginPath {
    fn load() -> io::Result<Self> {
        let base = super::default_shell();
        let shell = base.get_shell();
        let shell = Path::new(&shell);
        let script = match shell.file_name().and_then(|name| name.to_str()) {
            Some(
                "ash" | "bash" | "dash" | "ksh" | "mksh" | "oksh" | "pdksh" | "sh" | "yash" | "zsh",
            ) => r#"command printf '\000kade-login-path\000%s\000' "${PATH?}""#,
            Some("fish") => {
                r#"set -q PATH; and builtin printf '\000kade-login-path\000%s\000' "$PATH""#
            }
            Some("nu") => {
                r#"
let path = if ($env.PATH | describe) == "string" { $env.PATH } else { $env.PATH | str join ":" }
print -n $"(char nul)kade-login-path(char nul)($path)(char nul)"
"#
            }
            _ => return Err(ErrorKind::Unsupported.into()),
        };
        if !shell.is_absolute() {
            return Err(ErrorKind::Unsupported.into());
        }

        let home = base.get_env("HOME").map(Path::new);
        let (reader, writer) = UnixStream::pair()?;
        let reader = Async::new(reader)?;
        let mut child = Command::new(shell)
            .args(["-l", "-c", script])
            .current_dir(
                home.filter(|dir| dir.is_absolute())
                    .unwrap_or_else(|| Path::new("/")),
            )
            .env("SHELL", shell)
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        Self::read(&reader, &mut child)
    }

    fn read(reader: &Async<UnixStream>, child: &mut Child) -> io::Result<Self> {
        let pid = Pid::from_child(child);
        let output: io::Result<_> = block_on(or(
            async {
                let mut output = Vec::new();
                reader.take(MAX_OUTPUT + 1).read_to_end(&mut output).await?;
                if output.len() as u64 > MAX_OUTPUT {
                    return Err(ErrorKind::InvalidData.into());
                }
                let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
                while retry_on_intr(|| waitid(WaitId::Pid(pid), options))?.is_none() {
                    Timer::after(Duration::from_millis(10)).await;
                }
                Ok(output)
            },
            async {
                Timer::after(DEADLINE).await;
                Err(ErrorKind::TimedOut.into())
            },
        ));

        // Keep the leader unreaped until the group is killed so its ID cannot be reused.
        if kill_process_group(pid, Signal::KILL).is_err() {
            drop(child.kill());
        }
        let status = child.wait()?;
        let output = output?;
        if !status.success() {
            return Err(ErrorKind::InvalidData.into());
        }

        let mut fields = output.split_inclusive(|byte| *byte == 0);
        fields
            .find(|field| *field == MARKER)
            .ok_or(ErrorKind::InvalidData)?;
        let path = fields
            .next()
            .and_then(|field| field.strip_suffix(b"\0"))
            .ok_or(ErrorKind::InvalidData)?;
        Ok(Self(OsString::from_vec(path.to_vec())))
    }
}
