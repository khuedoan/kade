use super::super::print_api;
use super::super::targets::current_block;
use super::CONTEXT;
use anyhow::{Result, ensure};
use kade_server::programs::{
    self, AgentInvocation, AgentLaunch, HookAgent, Process, RestartReport,
};
use serde::Deserialize;
use std::fs::File;
use std::{env, io, process};
use uuid::Uuid;

#[derive(Deserialize)]
enum SessionEvent {
    SessionStart,
    Stop,
}

#[derive(Deserialize)]
struct SessionHook {
    hook_event_name: SessionEvent,
    session_id: String,
    transcript_path: Option<String>,
    cwd: String,
}

const MAX_HOOK_BYTES: u64 = 128 * 1024;

fn start() -> Result<()> {
    let Ok(Some(block)) = current_block() else {
        return Ok(());
    };
    print_api(&serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": format!("{CONTEXT} Current block ID: {block}."),
        }
    }))
}

pub(super) fn session(agent: HookAgent) -> Result<()> {
    use std::io::Read as _;

    let mut input = Vec::new();
    io::stdin()
        .take(MAX_HOOK_BYTES + 1)
        .read_to_end(&mut input)?;
    ensure!(
        input.len() as u64 <= MAX_HOOK_BYTES,
        "Agent hook input is too large"
    );

    let Ok(hook) = serde_json::from_slice::<SessionHook>(&input) else {
        return Ok(());
    };

    if matches!(hook.hook_event_name, SessionEvent::SessionStart) {
        start()?;
    }

    if let Ok(token) = env::var("OSC7577_TOKEN")
        && let Ok(session) = Uuid::parse_str(&hook.session_id)
        && let Some((owner, launch)) = owner(agent)
        && let Some(terminal) = owner.output()
    {
        let report = match (launch, hook.transcript_path.as_deref()) {
            (Some(launch), Some(transcript)) => RestartReport::Session {
                launch,
                session,
                cwd: &hook.cwd,
                transcript,
            },
            _ => RestartReport::Clear,
        };
        programs::write_restart_report(terminal, &token, owner.pid, report)?;
    }

    Ok(())
}

fn owner(agent: HookAgent) -> Option<(Process, Option<AgentLaunch>)> {
    let mut child = Process::read(process::id())?;

    for _ in 0..16 {
        if child.parent < 2 {
            return None;
        }

        child = Process::read(child.parent)?;
        if let Some(foreground) = child.foreground {
            if child.group != foreground {
                return None;
            }

            match agent.invocation(&child.arguments()?) {
                AgentInvocation::Unrelated => {}
                AgentInvocation::Refused => return Some((child, None)),
                AgentInvocation::Allowed(launch) => return Some((child, Some(launch))),
            }
        }
    }

    None
}

pub(super) fn pi(pid: &str, cwd: &str, transcript: Option<&str>) -> Result<()> {
    use anyhow::Context as _;

    let pid = pid.parse().context("Invalid Pi process ID")?;

    if let Ok(token) = env::var("OSC7577_TOKEN") {
        let terminal = File::options().write(true).open("/dev/tty")?;
        let report = transcript.map_or(RestartReport::Clear, |transcript| RestartReport::Pi {
            cwd,
            transcript,
        });
        programs::write_restart_report(terminal, &token, pid, report)?;
    }

    Ok(())
}
