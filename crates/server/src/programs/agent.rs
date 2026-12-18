//! Keep only the session selector and the explicitly supported launch options.

mod options;

use super::target::Transcript;
use super::{Error, Result};
use options::{CLAUDE, CODEX, Options, Rule};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// The agent that owns the active terminal and supplied the session event.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HookAgent {
    /// Claude Code, with an optional model name.
    Claude,
    /// Codex with an interactive conversation selector.
    Codex,
}

/// The agent policy's decision about a foreground process.
pub enum AgentInvocation {
    /// A different program owns this process.
    Unrelated,
    /// The agent started with options that Kade cannot restore safely.
    Refused,
    /// The agent can reopen a conversation that the hook confirms.
    Allowed(AgentLaunch),
}

/// An interactive launch whose conversation Kade can reopen.
pub struct AgentLaunch(Options);

pub(super) struct ResumeCommand<'a> {
    pub program: &'static str,
    pub arguments: Vec<&'a str>,
}

impl HookAgent {
    const fn rule(self) -> &'static Rule {
        match self {
            Self::Claude => &CLAUDE,
            Self::Codex => &CODEX,
        }
    }

    pub(super) const fn program(self) -> &'static str {
        self.rule().program
    }

    pub(super) fn named(name: &str) -> Option<Self> {
        [Self::Claude, Self::Codex]
            .into_iter()
            .find(|agent| agent.program() == name)
    }

    /// Check a NUL-separated command from the foreground process.
    #[must_use]
    pub fn invocation(self, command: &[u8]) -> AgentInvocation {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;

        let rule = self.rule();
        let mut words = command.split(|&byte| byte == 0);
        let program = words
            .next()
            .and_then(|arg| Path::new(OsStr::from_bytes(arg)).file_name());
        let prefix = match program.and_then(OsStr::to_str) {
            Some(program) if program == rule.program => 1,
            Some("node" | "nodejs" | "bun" | "bash" | "sh") => {
                let Some(script) = words.next() else {
                    return AgentInvocation::Unrelated;
                };
                let script = Path::new(OsStr::from_bytes(script));
                if !script.ends_with(rule.program) && !script.ends_with(rule.script) {
                    return AgentInvocation::Unrelated;
                }
                2
            }
            _ => return AgentInvocation::Unrelated,
        };

        let options = str::from_utf8(command)
            .ok()
            .and_then(|args| args.strip_suffix('\0'))
            .and_then(|args| Options::parse(self, args.split('\0').skip(prefix)));
        options.map_or(AgentInvocation::Refused, |options| {
            AgentInvocation::Allowed(AgentLaunch(options))
        })
    }
}

impl AgentLaunch {
    pub(super) const fn agent(&self) -> HookAgent {
        match self.0 {
            Options::Claude(_) => HookAgent::Claude,
            Options::Codex(_) => HookAgent::Codex,
        }
    }

    pub(super) fn resume<'a>(&'a self, session: &'a str) -> ResumeCommand<'a> {
        let rule = self.agent().rule();
        let mut arguments = vec![rule.selector, session];
        self.0.append(&mut arguments);
        ResumeCommand {
            program: rule.program,
            arguments,
        }
    }
}

fn valid_model(value: &str) -> bool {
    value.len() <= 256
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_:/[]".contains(&c))
}

// Native Pi reports a UUID for a local session and a full path for an external one.
// Reject duplicates so selecting a UUID cannot silently open a different file.
fn pi_session(cwd: &Path, id: &str) -> Result<PathBuf> {
    if Path::new(id).is_absolute() {
        return Ok(PathBuf::from(id));
    }

    let id = Uuid::parse_str(id)?;
    let suffix = format!("_{id}.jsonl");
    let project = cwd
        .strip_prefix("/")?
        .to_str()
        .ok_or(Error::ProjectName)?
        .replace(['/', '\\', ':'], "-");

    let sessions = kade_paths::home()?
        .join(".pi/agent/sessions")
        .join(format!("--{project}--"));

    let mut found = None;
    for file in fs::read_dir(sessions)? {
        let file = file?;
        if !file
            .file_name()
            .as_encoded_bytes()
            .ends_with(suffix.as_bytes())
        {
            continue;
        }
        if found.is_some() {
            return Err(Error::AmbiguousSession);
        }
        found = Some(file.path());
    }

    found.ok_or(Error::MissingSession)
}

pub(super) fn transcript(
    program: &Path,
    args: &[String],
    cwd: &Path,
    reported: Option<&Path>,
    source: Option<HookAgent>,
) -> Result<Option<Transcript>> {
    let name = program.file_name().and_then(|name| name.to_str());
    if let Some(agent) = source {
        if name != Some(agent.program()) {
            return Err(Error::AgentOptions);
        }
        check_hook_command(agent, args)?;
        return Ok(Some(Transcript::read(
            reported.ok_or(Error::MissingTranscript)?,
        )?));
    }

    let file = match (name, args) {
        (Some("pi"), [option, id]) if option == "--session" => {
            let path = pi_session(cwd, id)?;
            if reported.is_some_and(|file| file != path) {
                return Err(Error::TranscriptChanged);
            }

            Transcript::read(&path)?
        }
        (Some("pi"), _) => return Err(Error::AgentOptions),
        (Some(name), _)
            if name == CLAUDE.program || (name == CODEX.program && reported.is_some()) =>
        {
            return Err(Error::AgentOptions);
        }
        _ => return reported.map(Transcript::read).transpose(),
    };

    Ok(Some(file))
}

fn check_hook_command(agent: HookAgent, args: &[String]) -> Result<()> {
    let [_, id, ..] = args else {
        return Err(Error::AgentOptions);
    };
    let session = Uuid::parse_str(id)?.to_string();
    let words = || args.iter().map(String::as_str);
    let options = Options::parse(agent, words()).ok_or(Error::AgentOptions)?;
    let launch = AgentLaunch(options);
    if !launch.resume(&session).arguments.into_iter().eq(words()) {
        return Err(Error::AgentOptions);
    }

    Ok(())
}

pub(super) fn opens_in_shell(program: &Path, args: &[String]) -> bool {
    match program.file_name().and_then(|name| name.to_str()) {
        Some("pi") => true,
        Some(name) if name == CLAUDE.program => true,
        Some(name) if name == CODEX.program => {
            args.first().is_some_and(|arg| arg == CODEX.selector)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "b36ef561-ac47-4be2-867a-c7086df02dcb";

    fn launch(agent: HookAgent, command: &[u8]) -> Option<AgentLaunch> {
        match agent.invocation(command) {
            AgentInvocation::Allowed(launch) => Some(launch),
            AgentInvocation::Refused | AgentInvocation::Unrelated => None,
        }
    }

    #[test]
    fn lean_agent_traces() {
        let cases = include_str!("../../tests/fixtures/agent.tsv");
        let file = tempfile::NamedTempFile::new().unwrap();
        let cwd = file.path().parent().unwrap();
        assert_eq!(cases.lines().count(), 606);

        for case in cases.lines() {
            let (args, expected) = case.split_once('\t').unwrap();
            let mut raw = args.replace('|', "\0");
            raw.push('\0');
            let agent = if args.starts_with("claude") {
                HookAgent::Claude
            } else {
                assert!(args.starts_with("codex"), "{case}");
                HookAgent::Codex
            };
            let Some(launch) = launch(agent, raw.as_bytes()) else {
                assert_eq!(expected, "-", "{case}");
                continue;
            };

            let command = launch.resume(SESSION);
            assert_eq!(
                format!("{}|{}", command.program, command.arguments.join("|")),
                expected,
                "{case}"
            );

            let args: Vec<_> = command
                .arguments
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect();
            let transcript = transcript(
                Path::new(command.program),
                &args,
                cwd,
                Some(file.path()),
                Some(agent),
            );
            assert!(transcript.is_ok_and(|file| file.is_some()), "{case}");
        }
    }
}
