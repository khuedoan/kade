//! Run update commands and limit the output of channel checks.

use super::Nix;
use anyhow::{Context as _, Result, bail, ensure};
use std::ffi::OsStr;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};

const QUERY_TIMEOUT: Duration = Duration::from_secs(45);
const OUTPUT_LIMIT: u64 = 1024 * 1024;
const ERROR_LIMIT: u16 = 4096;

impl Nix {
    pub(super) fn query<'a>(
        &self,
        args: impl IntoIterator<Item = &'a str>,
        require_fresh: bool,
    ) -> Result<Vec<u8>> {
        let data = tempfile::tempdir()?;
        query(
            nix(&self.executable, data.path(), args)?,
            "Nix",
            require_fresh,
        )
    }
}

pub(super) fn tool(executable: &OsStr) -> Result<Command> {
    let inherited = env::var_os("PATH").unwrap_or_default();
    let absolute = env::split_paths(&inherited).filter(|dir| dir.is_absolute());
    let profiles = [
        kade_paths::home()?.join(".nix-profile/bin"),
        PathBuf::from("/run/current-system/sw/bin"),
        PathBuf::from("/nix/var/nix/profiles/default/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
    ];
    let mut command = Command::new(executable);
    command.env("PATH", env::join_paths(absolute.chain(profiles))?);
    Ok(command)
}

pub(super) fn nix<'a>(
    executable: &OsStr,
    data: &Path,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<Command> {
    let mut command = tool(executable)?;
    command
        .env("NIX_DATA_HOME", data)
        .args([
            "--quiet",
            "--extra-experimental-features",
            "nix-command flakes",
            "--option",
            "accept-flake-config",
            "false",
            "--option",
            "allow-import-from-derivation",
            "false",
            "--option",
            "require-sigs",
            "true",
            "--option",
            "connect-timeout",
            "10",
            "--option",
            "stalled-download-timeout",
            "15",
            "--option",
            "download-attempts",
            "1",
        ])
        .args(args)
        .args(["--no-update-lock-file", "--no-use-registries"])
        .stdin(Stdio::null());
    Ok(command)
}

pub(super) fn query(mut command: Command, tool: &str, require_fresh: bool) -> Result<Vec<u8>> {
    let mut output = tempfile::tempfile()?;
    let mut errors = tempfile::tempfile()?;
    let mut child = command
        .stdout(output.try_clone()?)
        .stderr(errors.try_clone()?)
        .spawn()
        .with_context(|| format!("Start {tool} to check the channel"))?;
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < QUERY_TIMEOUT => {
                thread::sleep(Duration::from_millis(20));
            }
            outcome => {
                drop(child.kill());
                drop(child.wait());
                outcome.with_context(|| format!("Wait for {tool}"))?;
                bail!("{tool} did not finish the update check in time. Check again.");
            }
        }
    };
    let error_size = errors.metadata()?.len();
    if !status.success() || require_fresh && error_size > 0 {
        errors.seek(SeekFrom::Start(
            error_size.saturating_sub(u64::from(ERROR_LIMIT)),
        ))?;
        let mut detail = Vec::new();
        errors
            .take(u64::from(ERROR_LIMIT))
            .read_to_end(&mut detail)?;
        succeeded(status, &detail, "Check the channel", tool)?;
        // A failed Git fetch can return a cached revision with exit status zero.
        bail!(
            "{tool} could not confirm a fresh channel result. {}",
            String::from_utf8_lossy(&detail).trim()
        );
    }
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= OUTPUT_LIMIT,
        "{tool} returned too much update data"
    );
    Ok(bytes)
}

pub(super) fn succeeded(
    status: ExitStatus,
    stderr: &[u8],
    operation: &str,
    tool: &str,
) -> Result<()> {
    if status.success() {
        return Ok(());
    }
    let detail = stderr
        .get(stderr.len().saturating_sub(usize::from(ERROR_LIMIT))..)
        .unwrap_or_default();
    bail!(
        "{operation}. {tool} exited with {status}. {}",
        String::from_utf8_lossy(detail).trim()
    )
}
