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

    #[test]
    fn claude_drops_the_prompt_and_authority_grants() {
        for input in [
            "claude\0fix the bug\0",
            "claude\0--dangerously-skip-permissions\0",
            "claude\0--name\0Named session\0fix the bug\0",
            "claude\0-n\0Short name\0",
            "claude\0--add-dir\0../brew\0",
            "claude\0--effort\0high\0",
            "claude\0--allowedTools\0Read\0Glob\0--verbose\0",
            "claude\0--allowed-tools=Read\0",
            "claude\0--verbose\0",
            "node\0/lib/@anthropic-ai/claude-code/cli.js\0--add-dir=../brew\0help me\0",
        ] {
            let launch =
                launch(HookAgent::Claude, input.as_bytes()).unwrap_or_else(|| panic!("{input:?}"));
            let command = launch.resume(SESSION);
            assert_eq!(command.program, "claude");
            assert_eq!(command.arguments, ["--resume", SESSION]);
        }

        let input = b"claude\0--model\0opus[1m]\0--allow-dangerously-skip-permissions\0--permission-mode=plan\0$(echo private)\0";
        let launch = launch(HookAgent::Claude, input).unwrap();
        assert_eq!(
            launch.resume(SESSION).arguments,
            [
                "--resume",
                SESSION,
                "--model",
                "opus[1m]",
                "--permission-mode",
                "plan"
            ]
        );
    }

    #[test]
    fn codex_keeps_the_session_and_only_supported_restrictions() {
        for input in [
            "codex\0",
            "codex\0resume\0",
            "codex\0resume\0--last\0",
            "codex\0resume\x006aea8a66-d058-4739-aa41-a70df39a9a75\0",
            "codex\0resume\x006aea8a66-d058-4739-aa41-a70df39a9a75\0fix the bug\0",
            "codex\0fix the bug\0",
            "codex\0a=b\0",
            "codex\0--yolo\0",
            "codex\0-m\0gpt-5\0",
            "codex\0--model=gpt-5\0--yolo\0fix the bug\0",
            "codex\0--search\0resume\0--last\0--model\0gpt-5\0",
            "codex\0--add-dir=../brew\0fix this\0--no-alt-screen\0",
            "codex\0--dangerously-bypass-approvals-and-sandbox\0",
            "/bin/sh\0/home/user/bin/codex\0",
            "node\0/lib/node_modules/@openai/codex/bin/codex.js\0",
        ] {
            let restored =
                launch(HookAgent::Codex, input.as_bytes()).unwrap_or_else(|| panic!("{input:?}"));
            let command = restored.resume(SESSION);
            assert_eq!(command.program, "codex");
            assert_eq!(command.arguments, ["resume", SESSION]);
            assert!(launch(HookAgent::Claude, input.as_bytes()).is_none());
        }

        let restricted = launch(
            HookAgent::Codex,
            b"codex\0-C\0work tree\0-a\0untrusted\0-s\0read-only\0",
        )
        .unwrap();
        assert_eq!(
            restricted.resume(SESSION).arguments,
            [
                "resume",
                SESSION,
                "--sandbox",
                "read-only",
                "--ask-for-approval",
                "untrusted"
            ]
        );

        for input in [
            "codex\0--full-auto\0",
            "codex\0--sandbox\0workspace-write\0-a\0on-request\0",
            "codex\0-C\0work tree\0-s\0read-only\0--ask-for-approval=never\0",
            "codex\0exec\0prompt\0",
            "codex\0app-server\0",
            "codex\0resume\0--last\0prompt\0",
            "codex\0resume\0--all\0",
            "codex\0resume\0bad-session\0",
            "codex\0--remote\0server\0",
            "codex\0--sandbox\0invalid\0",
            "codex\0--ask-for-approval\0--yolo\0",
            "codex\0--cd=a\0-C\0b\0",
            "codex\0--yolo\0-s\0read-only\0",
            "codex\0--full-auto\0--yolo\0",
            "codex\0--yolo=false\0",
            "codex\0--model\0--yolo\0",
            "codex\0-m\0gpt-5\0--model=gpt-5\0",
            "codex\0-m\0gpt-5\0exec\0",
            "codex\0--full-auto\0review\0",
            "codex\0--yolo\0mcp-server\0",
            "codex\0resume\0--last\0--last\0",
            "codex\0resume\x006aea8a66-d058-4739-aa41-a70df39a9a75\x006aea8a66-d058-4739-aa41-a70df39a9a75\0",
            "codex\0prompt\0resume\0",
            "codex\0--model=\0",
            "codex\0resume",
            "codex\0\0",
            "claude\0",
            "node\0/path/to/codex.js\0",
        ] {
            assert!(
                launch(HookAgent::Codex, input.as_bytes()).is_none(),
                "{input:?}"
            );
        }
    }

    #[test]
    fn interactive_options_do_not_hide_commands_or_malformed_input() {
        for (agent, name, flag) in [
            (HookAgent::Claude, "claude", "--verbose"),
            (HookAgent::Codex, "codex", "--search"),
        ] {
            for tail in [
                "exec",
                "mcp",
                "help",
                "login",
                "print",
                "plugin",
                "--help",
                "--unknown",
                "--version",
                "--add-dir",
                "--add-dir=",
                "--add-dir\0--help",
                "--add-dir\0bad\npath",
                "--model\0",
                "first\0second",
                "prompt\0--unknown",
                " \t",
                "-",
            ] {
                let raw = format!("{name}\0{flag}\0{tail}\0");
                assert!(launch(agent, raw.as_bytes()).is_none(), "{raw:?}");
            }
        }
    }

    #[test]
    fn only_recognized_agent_commands_can_resume() {
        for prefix in [
            "claude",
            "/bin/bash\0/bin/claude",
            "/bin/node\0/x/@anthropic-ai/claude-code/cli.js",
        ] {
            let command = format!("{prefix}\0--model\0provider:family-v1\0-r\0");
            assert!(
                launch(HookAgent::Claude, command.as_bytes()).is_some(),
                "{prefix}"
            );
        }

        for command in [
            "other\0claude\0",
            "claude\0\0",
            "claude\0--model=op\nus\0",
            "claude\0--model\0",
            "claude\0--resume\0broken\0",
            "claude\0--model\0--continue\0",
            "claude\0--print\0prompt\0",
            "claude\0--verbose\0-p\0",
            "claude\0--model=sonnet\0--print\0",
            "claude\0--permission-mode\0unknown\0",
            "claude\0--permission-mode=manual\0--permission-mode=plan\0",
            "claude\0--name\0",
            "claude\0--name=\0",
            "claude\0-n\0--print\0",
            "claude\0--name\0Private\0-p\0prompt\0",
            "claude\0--name=Private\0mcp\0",
            "claude\0--name\0bad\nname\0",
            "claude\0--effort=invalid\0",
            "claude\0--effort\0high\0--print\0",
            "claude\0--mcp-config\0--verbose\0",
            "claude\0--mcp-config\0project.json\0local.json\0-p\0",
            "claude\0--mcp-config=\0",
            "claude\0--allowedTools\0",
            "claude\0--allowed-tools\0Read\0Glob\0-p\0hello\0",
            "claude\0--effort\0high\0--mcp-config\0project.json\0local.json\0",
            "claude\0--effort=xhigh\0--strict-mcp-config\0--mcp-config={}\0",
            "claude\0--mcp-config\0{}\0--verbose\0fix the bug\0",
            "claude\0--verbose\0--permission-mode=acceptEdits\0fix the bug\0",
            "claude\0--append-system-prompt=Use short answers\0fix the bug\0",
            "claude\0--settings\0local settings.json\0",
            "claude\0--settings={}\0--append-system-prompt\0Use short answers\0",
            "claude\0--settings\0--print\0",
            "claude\0--settings\0{}\0--unknown\0",
            "claude\0--append-system-prompt=\0",
            "claude\0--append-system-prompt\0private text\0--print\0",
            "claude\0--permission-mode\0--print\0",
            "claude\0--dangerously-skip-permissions=yes\0",
            "claude\0--no-session-persistence\0",
            "claude\0--verbose\0auth\0",
            "claude\0plugin\0",
            "claude\0doctor\0",
            "claude\0--model\0opus",
        ] {
            assert!(
                launch(HookAgent::Claude, command.as_bytes()).is_none(),
                "{command:?}"
            );
        }

        let file = tempfile::NamedTempFile::new().unwrap();

        for (agent, options) in [
            ("pi", &["--session", "/tmp/missing", "--no-tools"][..]),
            ("pi", &["--session", "relative"][..]),
            ("pi", &["--session", "/dev/null"][..]),
            (
                "claude",
                &[
                    "--resume",
                    "b36ef561-ac47-4be2-867a-c7086df02dcb",
                    "--unsafe",
                ][..],
            ),
        ] {
            let words: Vec<_> = options.iter().map(|arg| (*arg).to_owned()).collect();
            assert!(
                transcript(
                    Path::new(agent),
                    &words,
                    Path::new("/"),
                    Some(file.path()),
                    HookAgent::named(agent)
                )
                .is_err(),
                "{options:?}"
            );
        }
    }

    #[test]
    fn hook_commands_require_a_source_and_exact_arguments() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let cwd = file.path().parent().unwrap();

        let check = |name: &str, source, args: &[&str], file, accepted| {
            let words: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
            let result = transcript(Path::new(name), &words, cwd, file, source);
            assert_eq!(result.is_ok(), accepted, "{name} {args:?}");
        };

        let claude = Some(HookAgent::Claude);
        let codex = Some(HookAgent::Codex);
        let transcript = Some(file.path());

        check(
            "claude",
            claude,
            &["--resume", SESSION, "--permission-mode", "manual"],
            transcript,
            true,
        );
        check(
            "codex",
            codex,
            &[
                "resume",
                SESSION,
                "--sandbox",
                "read-only",
                "--ask-for-approval",
                "untrusted",
            ],
            transcript,
            true,
        );
        check(
            "codex",
            None,
            &["resume", SESSION, "--no-daemon"],
            None,
            true,
        );
        check("claude", None, &["--resume", SESSION], transcript, false);
        check("codex", None, &["resume", SESSION], transcript, false);
        check("claude", codex, &["resume", SESSION], transcript, false);
        check("codex", codex, &["resume", SESSION], None, false);

        for tail in [
            &["--yolo"][..],
            &["--sandbox=read-only"],
            &["--sandbox", "read-only", "-a", "untrusted"],
            &["--ask-for-approval", "untrusted", "--sandbox", "read-only"],
            &["--sandbox", "read-only", "--sandbox", "read-only"],
            &["private prompt"],
        ] {
            let mut args = vec!["resume", SESSION];
            args.extend(tail);
            check("codex", codex, &args, transcript, false);
        }

        for tail in [
            ["--settings", "private.json"],
            ["--permission-mode", "bypassPermissions"],
        ] {
            let mut args = vec!["--resume", SESSION];
            args.extend(tail);
            check("claude", claude, &args, transcript, false);
        }
    }

    #[test]
    fn recognized_but_unsupported_agent_commands_are_refused() {
        for args in [
            &b"claude\0--bare\0"[..],
            b"claude\0--bg\0",
            b"claude\0--verbose\0attach\0",
            b"claude\0--strict-mcp-config\0",
            b"/bin/sh\0/bin/claude\0--settings\0private.json\0",
            b"claude\0--settings\0\xff\0",
        ] {
            assert!(matches!(
                HookAgent::Claude.invocation(args),
                AgentInvocation::Refused
            ));
        }
        assert!(matches!(
            HookAgent::Claude.invocation(b"codex\0"),
            AgentInvocation::Unrelated
        ));
    }
}
