//! Bind one `AppleScript` launch to the workspace that accepted it.

#[cfg(test)]
mod tests;

use anyhow::{Result, ensure};
use kade_client::api::{request_id, window_id};
use kade_client::connection::hosts;
use kade_client::host::{Host, WindowLaunch};
use kade_client::session::structure::LaunchDirectory;
use kade_config::Workspace;
use kade_protocol::BootId;
use kade_protocol::api::block::{LaunchOptions, Program};
use kade_protocol::api::session::{InitialWindow, SessionView};

pub(super) enum Project {
    New {
        name: Option<String>,
        folder: Option<String>,
        program: Option<Program>,
    },
    Run {
        session: SessionView,
        directory: LaunchDirectory,
        program: Program,
    },
}

pub(super) struct Launch {
    host: Host,
    epoch: BootId,
    project: Project,
}

impl Launch {
    pub(super) fn try_new(
        host: &Host,
        epoch: BootId,
        project: Project,
        machine: Option<&str>,
        config: &Workspace,
    ) -> Result<Self> {
        if host.is_remote() {
            ensure!(
                machine == Some(host.identity()),
                "Use on machine with the saved machine ID for a remote launch"
            );
            ensure!(
                config.macos_remote_script_launch,
                "Set workspace.macos_remote_script_launch = true to allow remote AppleScript launches"
            );
        } else {
            ensure!(
                config.macos_script_launch,
                "Set workspace.macos_script_launch = true to allow local AppleScript project launches"
            );
        }

        Ok(Self {
            host: host.clone(),
            epoch,
            project,
        })
    }

    pub(super) fn execute(self) -> Result<SessionView> {
        let Self {
            host,
            epoch,
            project,
        } = self;
        if let Some(client) = host.remote_client() {
            ensure!(
                hosts::list()?
                    .iter()
                    .any(|saved| saved.key.id() == client.target_id()),
                "The remote machine is no longer saved"
            );
        }

        let options = LaunchOptions {
            focus: Some(true),
            ..LaunchOptions::default()
        };
        match project {
            Project::New {
                name,
                folder,
                program,
            } => {
                let options = LaunchOptions {
                    keep_open: program.is_some(),
                    ..options
                };
                let receipt = host.create_session_with_window(
                    epoch,
                    name,
                    InitialWindow::Terminal {
                        id: Some(window_id()),
                        name: None,
                        cwd: folder,
                        argv: program,
                        options,
                    },
                )?;
                Ok(receipt.into_session())
            }
            Project::Run {
                session,
                directory,
                program,
            } => {
                host.launch_window(
                    epoch,
                    WindowLaunch {
                        request_id: request_id(),
                        id: window_id(),
                        session: Some(session.id),
                        directory,
                        program: Some(program),
                        options: LaunchOptions {
                            keep_open: true,
                            ..options
                        },
                    },
                )?;
                Ok(session)
            }
        }
    }
}

pub(super) fn program(command: String) -> Result<Program> {
    ensure!(!command.trim().is_empty(), "Expected a shell command");
    Ok(Program::try_from(vec![
        "/bin/sh".into(),
        "-c".into(),
        command,
    ])?)
}
