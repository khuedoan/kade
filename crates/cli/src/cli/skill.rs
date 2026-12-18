mod agent;
mod hooks;
mod profile;

use super::setup::{Change, Edit, read};
use anyhow::Result;
use clap::builder::PossibleValuesParser;
use clap::{Args, Subcommand};
use kade_server::programs::HookAgent;
use profile::AGENTS;
use serde_json::json;

const CONTEXT: &str = "This terminal runs in Kade. Read the kade skill for the user's session naming preference and workspace commands. Run kade whoami --json to check the current block.";
const NAMING: &str = "The user enabled task-based session naming. Once you know the task, use `kade session rename --current NAME` with a short, descriptive name. Do not put private data in the name.";

#[derive(Subcommand)]
pub(crate) enum Skill {
    /// Check the selected skills and hooks without changing them.
    Status(Agents),
    /// Print the instructions installed for coding agents.
    Show {
        /// Include the instructions for task-based session naming.
        #[arg(long)]
        session_naming: bool,
    },
    /// Install the Kade skill and integration for each selected agent.
    Setup {
        #[command(flatten)]
        options: Options,
        /// Ask agents to name the session after the task. Omit to keep the installed choice.
        #[arg(long, require_equals=true, num_args=0..=1, default_missing_value="true")]
        session_naming: Option<bool>,
    },
    /// Remove Kade's files and hooks from the selected agents.
    Remove(Options),
    #[command(subcommand, hide = true)]
    Hook(Hook),
}

#[derive(Subcommand)]
pub(crate) enum Hook {
    Claude,
    Codex,
    Pi {
        pid: String,
        cwd: String,
        transcript: Option<String>,
    },
}

#[derive(Args)]
pub(crate) struct Agents {
    /// Select an agent. Repeat for more agents. The default detects installed agents.
    #[arg(long, value_parser = PossibleValuesParser::new(AGENTS.into_iter().map(|(name, _)| name).chain(["all"])))]
    agent: Vec<String>,
    /// Manage just the skill in the current Git checkout.
    #[arg(long)]
    project: bool,
    /// Report paths and planned file operations as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub(crate) struct Options {
    #[command(flatten)]
    agents: Agents,
    /// Show changes without writing them.
    #[arg(long)]
    dry_run: bool,
}

pub(super) fn run(command: Skill) -> Result<()> {
    match command {
        Skill::Show { session_naming } => {
            print!(
                "{}",
                include_str!("../../../../docs/reference/agent-skill.md")
            );
            if session_naming {
                println!("\n{NAMING}");
            }
            Ok(())
        }
        Skill::Status(agents) => agents.run(None, false, None),
        Skill::Setup {
            options,
            session_naming,
        } => options
            .agents
            .run(Some(Change::Setup), options.dry_run, session_naming),
        Skill::Remove(options) => options
            .agents
            .run(Some(Change::Remove), options.dry_run, None),
        Skill::Hook(Hook::Claude) => agent::session(HookAgent::Claude),
        Skill::Hook(Hook::Codex) => agent::session(HookAgent::Codex),
        Skill::Hook(Hook::Pi {
            pid,
            cwd,
            transcript,
        }) => agent::pi(&pid, &cwd, transcript.as_deref()),
    }
}

impl Agents {
    fn run(&self, change: Option<Change>, dry_run: bool, naming: Option<bool>) -> Result<()> {
        let edits = profile::plan(change.unwrap_or(Change::Setup), self, naming)?;
        let mut files = Vec::new();
        for edit in edits {
            let state = match change {
                Some(_) => edit.action(),
                None if edit.before == edit.after => "Installed",
                None => "Setup required",
            };
            let review = change == Some(Change::Setup)
                && edit.path.ends_with("hooks.json")
                && edit.before != edit.after;
            if self.json {
                files.push(json!({"path":edit.path, "state":state, "review":review}));
            } else {
                println!("{state} {}", edit.path.display());
                if review {
                    println!("In Codex, review the new Kade hook with /hooks before you use it.");
                }
            }
            if change.is_some() && !dry_run {
                edit.apply()?;
            }
        }
        if self.json {
            let scope = if self.project { "project" } else { "user" };
            super::print_api(&json!({"scope":scope, "dry_run":dry_run, "files": files}))?;
        }
        Ok(())
    }
}
