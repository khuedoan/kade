//! Accept signed updates from live programs and check the saved target again at startup.

use super::target::{Directory, Executable, Transcript};
use super::{Error, Result, agent, process};
use crate::persistence::Store;
use crate::shell::{LoginEnvironment, Startup};
use crate::{platform, program_status};
use data_encoding::{BASE64_NOPAD, HEXLOWER};
use kade_session::BlockId;
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, iter, str};

#[derive(Serialize, Deserialize)]
pub(crate) struct Restart {
    executable: Executable,
    arguments: Vec<String>,
    cwd: Directory,
    session: u32,
    stamp: u64,
    transcript: Option<Transcript>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<agent::HookAgent>,
}

impl Restart {
    fn read(
        report: &Report<'_>,
        session: u32,
        stamp: u64,
        login: &LoginEnvironment,
    ) -> Option<Self> {
        let fields = &report.fields;
        let pid = report.pid;
        if fields.contains_key("clear") {
            return None;
        }
        let mut argv = fields.get("argv")?.split(',');
        let decode = |s: &str| program_status::decode(s, 4096).ok();
        let program = decode(argv.next()?)?;
        let arguments: Vec<_> = argv.take(256).map(decode).collect::<Option<_>>()?;
        if arguments.len() >= 256 {
            return None;
        }
        let path = match fields.get("cwd") {
            Some(arg) => PathBuf::from(decode(arg)?),
            None => platform::directory(pid)?,
        };
        let cwd = Directory::read(&path).ok()?;
        let executable = executable(&program, &cwd.path, login.search_paths())?;
        let file = match fields.get("file") {
            Some(arg) => Some(decode(arg)?),
            None => None,
        };
        let agent = match fields.get("agent") {
            Some(name) => Some(agent::HookAgent::named(name)?),
            None => None,
        };
        let transcript = agent::transcript(
            &executable.path,
            &arguments,
            &cwd.path,
            file.as_deref().map(Path::new),
            agent,
        )
        .ok()?;

        if process::stamp(pid, session) != Some(stamp) {
            return None;
        }
        Some(Self {
            executable,
            arguments,
            cwd,
            session,
            stamp,
            transcript,
            agent,
        })
    }

    pub(crate) fn active(&self, pid: Option<u32>) -> bool {
        pid.and_then(|pid| process::stamp(pid, self.session)) == Some(self.stamp)
    }

    pub(crate) fn command(&self, startup: &Startup) -> Result<CommandBuilder> {
        let command = self.executable.command(&self.arguments, &self.cwd)?;
        let program = &self.executable.path;
        let transcript = agent::transcript(
            program,
            &self.arguments,
            &self.cwd.path,
            self.transcript.as_ref().map(|file| file.path.as_path()),
            self.agent,
        )?;
        if transcript != self.transcript {
            return Err(Error::TranscriptChanged);
        }

        if agent::opens_in_shell(program, &self.arguments) {
            startup.resume(&command).ok_or(Error::ShellStartup)
        } else {
            Ok(command)
        }
    }
}

fn signature(body: &str, token: &str) -> String {
    use sha2::{Digest as _, Sha256};

    let mut digest = Sha256::new();
    digest.update(body);
    digest.update(b":");
    digest.update(token);

    HEXLOWER.encode(&digest.finalize())
}

/// A change to the conversation owned by a live terminal process.
pub enum RestartReport<'a> {
    /// Withdraw the previous command.
    Clear,
    /// Reopen the session confirmed by an interactive hook.
    Session {
        /// The checked foreground command.
        launch: agent::AgentLaunch,
        /// The conversation ID from the event.
        session: uuid::Uuid,
        /// The working directory from the event.
        cwd: &'a str,
        /// The conversation file from the event.
        transcript: &'a str,
    },
    /// Reopen a Pi session from its file.
    Pi {
        /// The working directory of the session.
        cwd: &'a str,
        /// The session file.
        transcript: &'a str,
    },
}

/// Tell the host how to resume a conversation after a restart. The token signs the report.
///
/// # Errors
/// Fails if the report is too large or the terminal cannot be written.
pub fn write_restart_report(
    mut terminal: impl Write,
    token: &str,
    pid: u32,
    report: RestartReport<'_>,
) -> Result<()> {
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let owner = format!("pid={pid}:time={time}");
    let save = |cwd: &str, transcript: &str, command, source: Option<agent::HookAgent>| {
        let argv = encoded_command(cwd, command);
        let cwd = BASE64_NOPAD.encode(cwd.as_bytes());
        let file = BASE64_NOPAD.encode(transcript.as_bytes());
        let mut body = format!("{owner}:argv={argv}:cwd={cwd}:file={file}:need=file");
        if let Some(agent) = source {
            body.push_str(",agent:agent=");
            body.push_str(agent.program());
        }
        body
    };
    let body = match report {
        RestartReport::Clear => format!("{owner}:clear=1"),
        RestartReport::Session {
            launch,
            session,
            cwd,
            transcript,
        } => save(
            cwd,
            transcript,
            launch.resume(&session.to_string()),
            Some(launch.agent()),
        ),
        RestartReport::Pi { cwd, transcript } => save(
            cwd,
            transcript,
            agent::ResumeCommand {
                program: "pi",
                arguments: vec!["--session", transcript],
            },
            None,
        ),
    };

    let mac = signature(&body, token);
    let report = format!("\x1b]7577;{body}:mac={mac}\x07");
    if report.len() > 16_384 {
        return Err(Error::ReportLimit);
    }

    terminal.write_all(report.as_bytes())?;
    Ok(())
}

fn encoded_command(cwd: &str, command: agent::ResumeCommand<'_>) -> String {
    let program = command.program;
    let resolved = fs::canonicalize(cwd)
        .ok()
        .and_then(|dir| executable(program, &dir, env::var_os("PATH")));
    let program = resolved
        .as_ref()
        .and_then(|executable| executable.path.to_str())
        .unwrap_or(program);

    iter::once(program)
        .chain(command.arguments)
        .map(|arg| BASE64_NOPAD.encode(arg.as_bytes()))
        .collect::<Vec<_>>()
        .join(",")
}

fn executable(
    name: &str,
    directory: &Path,
    paths: impl IntoIterator<Item = OsString>,
) -> Option<Executable> {
    let path = Path::new(name);
    if path.is_absolute() {
        return Executable::read(path).ok();
    }

    if name.is_empty()
        || name.starts_with('-')
        || name.contains(['/', '\\'])
        || name.as_bytes().get(1) == Some(&b':')
    {
        return None;
    }

    paths.into_iter().find_map(|path| {
        env::split_paths(&path)
            .filter(|dir| {
                dir.is_absolute() && fs::canonicalize(dir).is_ok_and(|dir| dir != directory)
            })
            .find_map(|dir| Executable::read(&dir.join(name)).ok())
    })
}

struct Report<'fields> {
    fields: HashMap<&'fields str, &'fields str>,
    pid: u32,
    time: u64,
    valid: bool,
}

impl<'fields> Report<'fields> {
    fn parse(raw: &'fields [u8], token: &str) -> Option<Self> {
        use subtle::ConstantTimeEq as _;
        let raw = str::from_utf8(raw).ok().filter(|s| s.is_ascii())?;
        let (body, mac) = raw.rsplit_once(":mac=")?;
        let expected = signature(body, token);
        if !bool::from(expected.as_bytes().ct_eq(mac.as_bytes())) {
            return None;
        }

        let mut fields = HashMap::new();
        let mut malformed = false;

        for pair in body.split(':') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            malformed |= !pair.contains('=')
                || key.is_empty()
                || !key.bytes().all(|c| c.is_ascii_lowercase())
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.,+/=-".contains(&c));
            malformed |= fields.insert(key, value).is_some();
        }

        let number = |key: &str, max| -> Option<u64> {
            let value = fields.get(key)?;
            if value.len() > max
                || value.starts_with('0')
                || !value.bytes().all(|c| c.is_ascii_digit())
            {
                return None;
            }

            value.parse().ok()
        };

        let pid = number("pid", 10)?.try_into().ok()?;
        let time = number("time", 12)?;

        let valid = !malformed
            && !fields.contains_key("mac")
            && fields.get("need").is_none_or(|needed| {
                needed.split(',').all(|field| match field {
                    "agent" => fields.contains_key("agent"),
                    "pid" | "time" | "argv" | "cwd" | "clear" | "need" | "mac" | "file" => true,
                    _ => false,
                })
            });

        Some(Self {
            fields,
            pid,
            time,
            valid,
        })
    }
}

struct Owner {
    pid: u32,
    stamp: u64,
    missing_since: Option<Instant>,
}

pub(crate) struct Resume {
    store: Store,
    login: Arc<LoginEnvironment>,
    pub(super) block: BlockId,
    pub token: String,
    times: HashMap<u32, u64>,
    owner: Option<Owner>,
}

impl Resume {
    pub(crate) fn new(store: Store, block: BlockId, login: Arc<LoginEnvironment>) -> Self {
        Self {
            store,
            login,
            block,
            token: format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
            times: HashMap::new(),
            owner: None,
        }
    }

    pub(super) fn report(&mut self, raw: &[u8], session: u32) -> Result<()> {
        let Some(report) = Report::parse(raw, &self.token) else {
            return Ok(());
        };

        let (pid, time) = (report.pid, report.time);
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        if now.abs_diff(time) > 60 || time < *self.times.get(&pid).unwrap_or(&0) {
            return Ok(());
        }

        self.times.retain(|_, time| *time >= now.saturating_sub(60));

        if report.valid
            && let Some(stamp) = process::stamp(pid, session)
        {
            self.times.insert(pid, time);
            if let Some(command) = Restart::read(&report, session, stamp, &self.login) {
                if let Err(error) = self.store.set_hint(self.block, pid, &command) {
                    self.revoke(pid)?;
                    return Err(error.into());
                }

                self.owner = Some(Owner {
                    pid,
                    stamp,
                    missing_since: None,
                });
                return Ok(());
            }
        }

        self.revoke(pid)
    }

    fn revoke(&mut self, pid: u32) -> Result<()> {
        if self.owner.take_if(|owner| owner.pid == pid).is_some() {
            self.store.clear(self.block, Some(pid))?;
        }
        Ok(())
    }

    pub(super) fn reap(&mut self, session: u32) -> Result<()> {
        if let Some(owner) = &mut self.owner {
            if process::stamp(owner.pid, session) == Some(owner.stamp) {
                owner.missing_since = None;
            } else if owner
                .missing_since
                .get_or_insert_with(Instant::now)
                .elapsed()
                .as_secs()
                >= 2
            {
                let pid = owner.pid;
                self.revoke(pid)?;
            }
        }

        Ok(())
    }

    pub(super) fn exit(&mut self) -> Result<()> {
        Ok(self.store.clear(self.block, None)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_reports_keep_the_owner_for_revocation() -> Result<()> {
        let mut bytes = Vec::new();
        write_restart_report(&mut bytes, "local", 42, RestartReport::Clear)?;
        let raw = bytes
            .strip_prefix(b"\x1b]7577;")
            .unwrap()
            .strip_suffix(b"\x07")
            .unwrap();
        let report = Report::parse(raw, "local").unwrap();
        assert!(report.valid && report.fields.contains_key("clear"));
        assert_eq!(report.pid, 42);
        assert!(Report::parse(raw, "other").is_none());
        for malformed in ["pid=42:time=2:need=future", "pid=42:time=2:need=file,agent"] {
            let signed = format!("{malformed}:mac={}", signature(malformed, "local"));
            let report = Report::parse(signed.as_bytes(), "local").unwrap();
            assert!(!report.valid);
            assert_eq!(report.pid, 42);
        }
        Ok(())
    }

    #[test]
    fn restart_lookup_excludes_the_restored_directory() -> Result<()> {
        let search = || [OsString::from("/bin")];
        let restored = fs::canonicalize("/bin")?;

        assert!(executable("sh", Path::new("/"), search()).is_some());
        assert!(executable("sh", &restored, search()).is_none());
        assert!(executable("/bin/sh", &restored, search()).is_some());
        assert!(executable("/missing/command", &restored, search()).is_none());

        Ok(())
    }
}
