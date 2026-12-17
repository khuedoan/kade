//! Select the advertised TERM using only this account's installed capabilities.

use serde::Serialize;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read as _;
use std::path::PathBuf;
use std::{env, io, str};

/// Native entry installed by the CLI.
pub const NAME: &str = "xterm-kade";
/// Standard entry for hosts without the native description.
pub const DEFAULT: &str = "xterm-256color";

/// Keep the emulator's capabilities and add the host's OSC 7501 status report.
#[must_use]
pub fn source() -> String {
    let mut text = format!("{NAME}|Kade terminal emulator,\n\tPst=\\E]7501;%p1%s\\E\\\\,\n");
    for line in kade_terminal::terminfo_capabilities() {
        text.push_str(line);
        text.push('\n');
    }
    text
}

const MAX_GUARD_BYTES: u64 = 16 * 1024;
const PREFIX: &str = "Match originalhost *";
const SUFFIX: &str =
    " exec \"test x\\\"$TERM\\\" = xxterm-kade\"\n    SetEnv TERM=xterm-256color\nHost *\n";

/// Account-owned files. The compiled entry stays under HOME for ncurses.
pub struct Account {
    /// Compiled terminfo directory.
    pub directory: PathBuf,
    /// SSH configuration to include the guard from.
    pub ssh: PathBuf,
    /// Kade-owned SSH rules.
    pub guard: PathBuf,
}

impl Account {
    /// Resolve per-account paths without creating them.
    ///
    /// # Errors
    /// Return the missing home or configuration directory.
    pub fn locate() -> Result<Self, kade_paths::Error> {
        let home = kade_paths::home()?;
        Ok(Self {
            directory: home.join(".terminfo"),
            ssh: home.join(".ssh/config"),
            guard: kade_paths::config()?.join("ssh_config"),
        })
    }

    /// A quoted OpenSSH Include for an absolute path without token or glob expansion.
    #[must_use]
    pub fn include(&self) -> Option<String> {
        let path = self.guard.to_str()?;
        if path
            .chars()
            .any(|c| c.is_control() || "\"\\%$*?[]".contains(c))
        {
            return None;
        }
        Some(format!("Include \"{path}\"\n"))
    }

    /// Check the exact Include line installed by setup.
    #[must_use]
    pub fn included(&self) -> bool {
        let Some(line) = self.include() else {
            return false;
        };
        let mut bytes = vec![0; line.len()];
        self.ssh.is_file()
            && File::open(&self.ssh)
                .and_then(|mut file| file.read_exact(&mut bytes))
                .is_ok()
            && bytes == line.as_bytes()
    }

    /// Find the native compiled entry on ncurses systems with character or hex directories.
    #[must_use]
    pub fn entry(&self) -> Option<PathBuf> {
        ["x", "78"]
            .into_iter()
            .map(|dir| self.directory.join(dir).join(NAME))
            .find(|path| {
                let mut magic = [0; 2];
                path.is_file()
                    && File::open(path)
                        .and_then(|mut file| file.read_exact(&mut magic))
                        .is_ok()
                    && matches!(magic, [0x1a, 1] | [0x1e, 2])
            })
    }

    /// Read the guard only when installed. Reject manually altered rules.
    ///
    /// # Errors
    /// Report unreadable or unrecognized account configuration.
    pub fn hosts(&self) -> io::Result<Option<BTreeSet<String>>> {
        let Some(bytes) = kade_paths::read_private(&self.guard, MAX_GUARD_BYTES)? else {
            return Ok(None);
        };
        let text = str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        hosts(text).map(Some).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Unrecognized Kade SSH guard")
        })
    }

    /// Report the effective name for the next shell.
    #[must_use]
    pub fn status(&self) -> Status {
        let entry = self.entry();
        let hosts = self.hosts().ok().flatten();
        let guarded = hosts.is_some() && self.included();
        let (term, reason) = match override_term() {
            Some(name) => (name, "KADE_TERM is set"),
            None if entry.is_none() => (DEFAULT.into(), "The Kade entry is missing"),
            None if !guarded => (DEFAULT.into(), "The SSH guard is missing or changed"),
            None => (NAME.into(), "The Kade entry and SSH guard are installed"),
        };
        Status {
            term,
            reason,
            entry,
            guarded,
            hosts: hosts.unwrap_or_default(),
        }
    }
}

/// The name and installation state used to start a new terminal.
#[derive(Serialize)]
pub struct Status {
    /// Value exported to new processes.
    pub term: String,
    /// Explanation of the selection.
    pub reason: &'static str,
    /// Location of the compiled description, if found.
    pub entry: Option<PathBuf>,
    /// A valid guard is included before account SSH settings.
    pub guarded: bool,
    /// SSH aliases that have the native entry.
    pub hosts: BTreeSet<String>,
}

fn override_term() -> Option<String> {
    env::var("KADE_TERM").ok().filter(|value| !value.is_empty())
}

fn hosts(text: &str) -> Option<BTreeSet<String>> {
    let list = text.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let mut hosts = BTreeSet::new();
    if list.is_empty() {
        return Some(hosts);
    }
    for host in list.strip_prefix(",!")?.split(",!") {
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
        {
            return None;
        }
        hosts.insert(host.to_owned());
    }
    Some(hosts)
}

/// Render rules with literal SSH host exceptions.
///
/// # Errors
/// Reject a hostname that could change the SSH rule.
pub fn guard(exceptions: &BTreeSet<String>) -> io::Result<String> {
    let mut text = PREFIX.to_owned();
    for host in exceptions {
        text.push_str(",!");
        text.push_str(host);
    }
    text.push_str(SUFFIX);
    if text.len() as u64 > MAX_GUARD_BYTES || hosts(&text).as_ref() != Some(exceptions) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(text)
}

pub(crate) fn term() -> String {
    Account::locate().map_or_else(
        |_| override_term().unwrap_or_else(|| DEFAULT.to_owned()),
        |account| account.status().term,
    )
}
