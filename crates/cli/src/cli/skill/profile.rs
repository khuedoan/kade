//! Plan per-account hooks and repository guides without loading project code.

use super::{Agents, CONTEXT, Change, Edit, hooks, read};
use anyhow::{Context as _, Result, ensure};
use std::path::{Path, PathBuf};
use std::{env, fs};

const SKILL: &str = concat!(
    "---\nname: kade\ndescription: Manage Kade blocks, windows and jobs when the user requests workspace automation.\n---\n\n",
    "Run `kade skill show` and follow its instructions for this version of Kade.\n"
);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Agent {
    Claude,
    Codex,
    Pi,
    OpenCode,
}

pub(super) const AGENTS: [(&str, Agent); 4] = [
    ("claude", Agent::Claude),
    ("codex", Agent::Codex),
    ("pi", Agent::Pi),
    ("opencode", Agent::OpenCode),
];

impl Agent {
    fn root(self, home: &Path) -> PathBuf {
        match self {
            Self::Claude => configured("CLAUDE_CONFIG_DIR", home.join(".claude")),
            Self::Codex => configured("CODEX_HOME", home.join(".codex")),
            Self::Pi => configured("PI_CODING_AGENT_DIR", home.join(".pi/agent")),
            Self::OpenCode => configured("XDG_CONFIG_HOME", home.join(".config")).join("opencode"),
        }
    }

    fn integration(self, root: &Path, change: Change) -> Result<Edit> {
        let js = |source: &str| source.replace("__CONTEXT__", CONTEXT);
        match self {
            Self::Claude => {
                hooks::session(root.join("settings.json"), change, "kade skill hook claude")
            }
            Self::Codex => hooks::session(root.join("hooks.json"), change, "kade skill hook codex"),
            Self::Pi => Edit::owned(
                root.join("extensions/kade.ts"),
                js(include_str!("pi.ts")),
                change,
            ),
            Self::OpenCode => Edit::owned(
                root.join("plugins/kade.js"),
                js(include_str!("opencode.js")),
                change,
            ),
        }
    }
}

fn configured(key: &str, fallback: PathBuf) -> PathBuf {
    env::var_os(key)
        .filter(|value| !value.is_empty())
        .map_or(fallback, PathBuf::from)
}

fn installed(name: &str, root: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    root.is_dir()
        || env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|dir| {
            fs::metadata(dir.join(name))
                .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        })
}

pub(super) fn plan(change: Change, agents: &Agents, naming: Option<bool>) -> Result<Vec<Edit>> {
    let home = kade_paths::home()?;
    let selected = |name| agents.agent.iter().any(|arg| arg == name || arg == "all");
    if agents.project {
        let cwd = env::current_dir()?;
        let root = cwd
            .ancestors()
            .find(|path| path.join(".git").exists())
            .context("The --project option requires a Git checkout")?;
        let mut guides = Vec::new();
        if agents.agent.is_empty() || ["pi", "codex", "opencode"].into_iter().any(selected) {
            guides.push(".agents");
        }
        if selected("claude")
            || agents.agent.is_empty() && installed("claude", &Agent::Claude.root(&home))
        {
            guides.push(".claude");
        }
        return guides
            .into_iter()
            .map(|dir| {
                let path = root.join(dir).join("skills/kade/SKILL.md");
                for parent in path.ancestors().take_while(|parent| *parent != root) {
                    ensure!(
                        !parent.is_symlink(),
                        "Refusing a project link at {}",
                        parent.display()
                    );
                }
                guide(path, change, naming)
            })
            .collect();
    }

    let mut edits = Vec::new();
    for (name, agent) in AGENTS {
        let root = agent.root(&home);
        let skill = if agent == Agent::Codex {
            home.join(".agents/skills/kade/SKILL.md")
        } else {
            root.join("skills/kade/SKILL.md")
        };
        let include = if agents.agent.is_empty() {
            installed(name, &root) || change == Change::Remove && skill.is_file()
        } else {
            selected(name)
        };
        if include {
            ensure!(root.is_absolute(), "Expected an absolute path for {name}");
            edits.push(guide(skill, change, naming)?);
            edits.push(agent.integration(&root, change)?);
        }
    }
    if edits.is_empty() {
        edits.push(guide(
            home.join(".agents/skills/kade/SKILL.md"),
            change,
            naming,
        )?);
    }
    Ok(edits)
}

fn guide(path: PathBuf, change: Change, naming: Option<bool>) -> Result<Edit> {
    let named = SKILL.replace("skill show", "skill show --session-naming");
    let before = read(&path)?;
    let enabled = match before.as_deref() {
        Some(text) if text == named => true,
        Some(SKILL) | None => false,
        Some(_) => anyhow::bail!("Preserved an existing skill at {}", path.display()),
    };
    let after = (change == Change::Setup).then(|| {
        if naming.unwrap_or(enabled) {
            named
        } else {
            SKILL.to_owned()
        }
    });
    Ok(Edit {
        path,
        before,
        after,
    })
}
