use super::{HookAgent, valid_model};
use std::iter::Peekable;
use uuid::Uuid;

pub(super) struct Rule {
    pub program: &'static str,
    pub script: &'static str,
    pub selector: &'static str,
}

pub(super) const CLAUDE: Rule = Rule {
    program: "claude",
    script: "@anthropic-ai/claude-code/cli.js",
    selector: "--resume",
};

pub(super) const CODEX: Rule = Rule {
    program: "codex",
    script: "@openai/codex/bin/codex.js",
    selector: "resume",
};

pub(super) enum Options {
    Claude(ClaudeOptions),
    Codex(CodexOptions),
}

#[derive(Default)]
pub(super) struct ClaudeOptions {
    model: Option<String>,
    permission: Option<ClaudeMode>,
}

enum ClaudeMode {
    Plan,
    Manual,
}

#[derive(Default)]
pub(super) struct CodexOptions {
    sandbox: Option<Sandbox>,
    approval: Option<Approval>,
}

enum Sandbox {
    ReadOnly,
}

enum Approval {
    Untrusted,
}

impl Options {
    pub(super) fn parse<'a>(
        agent: HookAgent,
        words: impl Iterator<Item = &'a str>,
    ) -> Option<Self> {
        match agent {
            HookAgent::Claude => claude(words.peekable()).map(Self::Claude),
            HookAgent::Codex => codex(words).map(Self::Codex),
        }
    }

    pub(super) fn append<'a>(&'a self, arguments: &mut Vec<&'a str>) {
        match self {
            Self::Claude(options) => {
                if let Some(model) = &options.model {
                    arguments.extend(["--model", model]);
                }
                if let Some(mode) = &options.permission {
                    let value = match mode {
                        ClaudeMode::Plan => "plan",
                        ClaudeMode::Manual => "manual",
                    };
                    arguments.extend(["--permission-mode", value]);
                }
            }
            Self::Codex(options) => {
                if matches!(options.sandbox, Some(Sandbox::ReadOnly)) {
                    arguments.extend(["--sandbox", "read-only"]);
                }
                if matches!(options.approval, Some(Approval::Untrusted)) {
                    arguments.extend(["--ask-for-approval", "untrusted"]);
                }
            }
        }
    }
}

fn option(word: &str) -> (&str, Option<&str>) {
    if !word.starts_with('-') {
        return (word, None);
    }

    word.split_once('=')
        .map_or((word, None), |(name, value)| (name, Some(value)))
}

fn value<'a>(
    inline: Option<&'a str>,
    words: &mut impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let value = inline.or_else(|| words.next())?;
    (!value.starts_with('-') && !value.trim().is_empty() && !value.contains(char::is_control))
        .then_some(value)
}

fn choice<'a>(
    inline: Option<&'a str>,
    words: &mut impl Iterator<Item = &'a str>,
    allowed: &[&str],
) -> Option<()> {
    allowed.contains(&value(inline, words)?).then_some(())
}

fn prompt(word: &str) -> bool {
    !word.starts_with('-')
        && !word.trim().is_empty()
        && !matches!(
            word,
            "auth"
                | "completion"
                | "completions"
                | "config"
                | "doctor"
                | "exec"
                | "help"
                | "login"
                | "logout"
                | "mcp"
                | "mcp-server"
                | "plugin"
                | "plugins"
                | "print"
                | "remote"
                | "remote-control"
                | "serve"
                | "server"
                | "update"
                | "upgrade"
        )
}

fn claude_prompt(word: &str) -> bool {
    prompt(word)
        && !matches!(
            word,
            "accept-program"
                | "agents"
                | "attach"
                | "auto-mode"
                | "gateway"
                | "import"
                | "install"
                | "kill"
                | "logs"
                | "purge"
                | "respawn"
                | "rm"
                | "setup-token"
                | "stop"
                | "ultrareview"
        )
}

fn claude<'a>(mut words: Peekable<impl Iterator<Item = &'a str>>) -> Option<ClaudeOptions> {
    let mut selector = false;
    let mut permission = false;
    let mut prompted = false;
    let mut options = ClaudeOptions::default();

    while let Some(word) = words.next() {
        match option(word) {
            ("-c" | "--continue", None) if !selector => selector = true,
            ("-r" | "--resume", inline) if !selector => {
                let id = inline.or_else(|| words.next_if(|word| !word.starts_with('-')));
                if let Some(id) = id {
                    Uuid::parse_str(id).ok()?;
                }
                selector = true;
            }
            ("--model", inline) if options.model.is_none() => {
                let name = value(inline, &mut words).filter(|name| valid_model(name))?;
                options.model = Some(name.to_owned());
            }
            ("--permission-mode", inline) if !permission => {
                options.permission = match value(inline, &mut words)? {
                    "plan" => Some(ClaudeMode::Plan),
                    "manual" => Some(ClaudeMode::Manual),
                    "bypassPermissions" => None,
                    _ => return None,
                };
                permission = true;
            }
            ("--dangerously-skip-permissions", None) if !permission => permission = true,
            ("--effort", inline) => {
                let levels = ["low", "medium", "high", "xhigh", "max", "ultracode"];
                choice(inline, &mut words, &levels)?;
            }
            ("--allowedTools" | "--allowed-tools", inline) => {
                value(inline, &mut words).filter(|tool| claude_prompt(tool))?;
                while words.peek().is_some_and(|word| !word.starts_with('-')) {
                    value(None, &mut words).filter(|tool| claude_prompt(tool))?;
                }
            }
            ("--add-dir", inline) => {
                value(inline, &mut words).filter(|dir| claude_prompt(dir))?;
                while words
                    .peek()
                    .is_some_and(|word| !word.starts_with('-') && (prompted || word.contains('/')))
                {
                    value(None, &mut words).filter(|dir| claude_prompt(dir))?;
                }
            }
            ("--verbose" | "--allow-dangerously-skip-permissions", None) => {}
            ("-n" | "--name", inline) => {
                value(inline, &mut words)?;
            }
            _ if !prompted && claude_prompt(word) => prompted = true,
            _ => return None,
        }
    }

    Some(options)
}

enum CodexSession {
    New,
    Resume,
    ById,
    Complete,
}

fn codex<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<CodexOptions> {
    use CodexSession::{ById, Complete, New, Resume};

    let mut session = New;
    let mut model = false;
    let mut options = CodexOptions::default();
    let mut bypass = false;
    let mut directory = false;

    while let Some(word) = words.next() {
        match option(word) {
            ("resume", None) if matches!(session, New) => session = Resume,
            ("--last", None) if matches!(session, Resume) => session = Complete,
            ("--model" | "-m", inline) if !model => {
                value(inline, &mut words).filter(|name| valid_model(name))?;
                model = true;
            }
            ("--yolo" | "--dangerously-bypass-approvals-and-sandbox", None)
                if !bypass && options.approval.is_none() && options.sandbox.is_none() =>
            {
                bypass = true;
            }
            ("--ask-for-approval" | "-a", inline) if !bypass && options.approval.is_none() => {
                choice(inline, &mut words, &["untrusted"])?;
                options.approval = Some(Approval::Untrusted);
            }
            ("--sandbox" | "-s", inline) if !bypass && options.sandbox.is_none() => {
                choice(inline, &mut words, &["read-only"])?;
                options.sandbox = Some(Sandbox::ReadOnly);
            }
            ("--search" | "--no-alt-screen", None) => {}
            ("--cd" | "-C", inline) if !directory => {
                value(inline, &mut words)?;
                directory = true;
            }
            ("--add-dir", inline) => {
                value(inline, &mut words)?;
            }
            (
                "a"
                | "app"
                | "app-server"
                | "apply"
                | "cloud"
                | "cloud-tasks"
                | "debug"
                | "e"
                | "execpolicy"
                | "features"
                | "fork"
                | "resume"
                | "review"
                | "sandbox"
                | "stdio-to-uds"
                | "responses-api-proxy",
                _,
            ) => return None,
            _ if matches!(session, Resume) && Uuid::parse_str(word).is_ok() => session = ById,
            _ if matches!(session, ById) && Uuid::parse_str(word).is_ok() => return None,
            _ if matches!(session, New | ById) && prompt(word) => session = Complete,
            _ => return None,
        }
    }

    Some(options)
}
