mod publisher;
mod upgrade;

pub(super) use publisher::enable as enable_publisher;
pub(super) use upgrade::{ManagedUpload, apply_upload};

use super::super::local::Workspace;
use super::file::{self, Definition};
use super::report::{Output, Warning};
use super::{Change, Startup};
use anyhow::{Context as _, Result, ensure};
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs};

const UNIT: &str = "kade-workspace.service";
const MARKER: &str = "# Created by kade server install";

pub(super) fn apply(change: Change, startup: Startup, output: Output) -> Result<Option<Warning>> {
    let _lock = file::lock()?;
    let definition = definition()?;
    let before = definition.read()?;
    if matches!(change, Change::Uninstall) && before.is_none() {
        return publisher::remove().map(|()| None);
    }

    let fragment =
        file::output(systemctl().args(["show", "--property=FragmentPath", "--value", UNIT]))?;
    check_fragment(&definition, fragment.trim_end_matches('\n'))?;

    match change {
        Change::Install => {
            let executable = fs::canonicalize(env::current_exe()?)?;
            install(
                &definition,
                before.as_deref(),
                &render(&executable)?,
                startup,
                output,
            )
        }
        Change::Uninstall => {
            publisher::remove()?;
            file::output(systemctl().args(["disable", "--now", UNIT]))?;
            kade_paths::remove_state_file(&definition.path)?;
            file::output(systemctl().arg("daemon-reload"))?;
            Ok(None)
        }
    }
}

fn definition() -> Result<Definition> {
    unit_definition(UNIT, MARKER)
}

fn unit_definition(unit: &str, marker: &'static str) -> Result<Definition> {
    let config = kade_paths::config()?;
    let directory = config
        .parent()
        .context("Cannot find the user configuration directory")?;
    Ok(Definition::new(
        directory.join("systemd/user").join(unit),
        marker,
    ))
}

fn check_fragment(definition: &Definition, fragment: &str) -> Result<()> {
    let unit = definition
        .path
        .file_name()
        .context("Missing systemd unit name")?;
    ensure!(
        fragment.is_empty()
            || Path::new(fragment) == definition.path
            || fs::canonicalize(fragment).is_ok_and(
                |path| fs::canonicalize(&definition.path).is_ok_and(|owned| owned == path)
            ),
        "Refusing to change {} from {fragment}",
        unit.to_string_lossy()
    );

    Ok(())
}

fn render(executable: &Path) -> Result<String> {
    let executable = quote(file::path_text(executable)?);
    let environment = environment()?;
    Ok(format!(
        "{MARKER}\n\
        [Unit]\nDescription=Kade workspace\n\n\
        [Service]\nType=exec\nExecStart=:{executable} host\n\
        WorkingDirectory=%h\nEnvironment=KADE_SOCKET=%t/kade/tty.sock\n{environment}\
        Restart=on-failure\nRestartSec=2s\nKillMode=mixed\n\n\
        [Install]\nWantedBy=default.target\n"
    ))
}

fn environment() -> Result<String> {
    let mut environment = String::new();
    for (key, path) in file::xdg_overrides() {
        let value = quote(&format!("{key}={}", file::path_text(&path)?));
        writeln!(environment, "Environment={value}")?;
    }
    Ok(environment)
}

fn install(
    definition: &Definition,
    before: Option<&str>,
    service: &str,
    startup: Startup,
    output: Output,
) -> Result<Option<Warning>> {
    definition.write(before, service)?;
    file::output(systemctl().arg("daemon-reload"))?;
    let mut enable = systemctl();
    enable.arg("enable");
    if !running()? {
        enable.arg("--now");
    }
    file::output(enable.arg(UNIT))?;
    if matches!(startup, Startup::AtBoot)
        && let Err(error) = file::output(Command::new("loginctl").arg("enable-linger"))
    {
        if matches!(output, Output::Human) {
            eprintln!("Kade starts at sign-in. Cannot enable account lingering. {error}");
        }
        return Ok(Some(Warning::AccountLingeringUnavailable));
    }
    Ok(None)
}

fn quote(value: &str) -> String {
    let value = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{value}\"")
}

fn running() -> Result<bool> {
    let Some(directory) = kade_paths::workspace_dir() else {
        return Ok(false);
    };
    Workspace::try_new(directory.join("tty.sock"))?.ready(Instant::now() + Duration::from_secs(3))
}

fn systemctl() -> Command {
    let mut command = Command::new("systemctl");
    command.arg("--user");
    command
}
