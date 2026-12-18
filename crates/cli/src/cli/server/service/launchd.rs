use super::Change;
use super::file::{self, Definition};
use anyhow::{Context as _, Result, ensure};
use rustix::process;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::{env, iter};

const LABEL: &str = "com.khuedoan.kade.workspace";
const MARKER: &str = "<!-- Created by kade server install -->";

pub(super) fn apply(change: Change) -> Result<()> {
    let _lock = file::lock()?;
    let definition = Definition::new(
        kade_paths::home()?
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")),
        MARKER,
    );
    let before = definition.read()?;
    if matches!(change, Change::Uninstall) && before.is_none() {
        return Ok(());
    }

    let domain = format!("gui/{}", process::getuid().as_raw());
    let target = format!("{domain}/{LABEL}");
    let loaded = loaded(&domain, &target, &definition.path)?;
    ensure!(
        !loaded || before.is_some(),
        "Refusing to change the existing {target} job"
    );

    match change {
        Change::Install => {
            let plist = plist()?;
            definition.write(before.as_deref(), &plist)?;
            file::output(Command::new("launchctl").args(["enable", &target]))?;
            if loaded {
                file::output(Command::new("launchctl").args(["kickstart", &target]))?;
            } else {
                file::output(
                    Command::new("launchctl")
                        .args(["bootstrap", &domain])
                        .arg(&definition.path),
                )?;
            }
        }
        Change::Uninstall => {
            if loaded {
                file::output(Command::new("launchctl").args(["bootout", &target]))?;
            }
            kade_paths::remove_state_file(&definition.path)?;
        }
    }
    Ok(())
}

fn loaded(domain: &str, target: &str, definition: &Path) -> Result<bool> {
    let output = Command::new("launchctl").args(["print", target]).output()?;
    if !output.status.success() {
        file::output(Command::new("launchctl").args(["print", domain]))
            .context("Kade startup requires a signed-in macOS user")?;
        return Ok(false);
    }

    let details = String::from_utf8(output.stdout)?;
    let path = details
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("path = "))
        .context("Cannot identify the existing launch agent")?;
    let installed = kade_paths::canonicalize(definition)?;
    ensure!(
        kade_paths::canonicalize(Path::new(path))? == installed,
        "Refusing to change the existing {target} job at {path}"
    );
    Ok(true)
}

fn plist() -> Result<String> {
    let executable = xml(file::path_text(&env::current_exe()?)?);
    let home = xml(file::path_text(&kade_paths::home()?)?);
    let socket = kade_paths::workspace_dir()
        .context("Cannot find the default workspace")?
        .join("tty.sock");
    let mut environment = String::new();
    for (key, path) in iter::once(("KADE_SOCKET", socket)).chain(file::xdg_overrides()) {
        let value = xml(file::path_text(&path)?);
        writeln!(environment, "<key>{key}</key><string>{value}</string>")?;
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        {MARKER}\n\
        <plist version=\"1.0\"><dict>\n\
        <key>Label</key><string>{LABEL}</string>\n\
        <key>ProgramArguments</key><array><string>{executable}</string><string>host</string></array>\n\
        <key>WorkingDirectory</key><string>{home}</string>\n\
        <key>EnvironmentVariables</key><dict>\n{environment}</dict>\n\
        <key>RunAtLoad</key><true/>\n\
        <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n\
        </dict></plist>\n"
    ))
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
