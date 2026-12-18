//! Compile account-specific capabilities and advertise them only with a working SSH guard.

mod ssh;

use super::print_api;
use super::setup::Change;
use anyhow::{Context as _, Result, ensure};
use clap::{Args, Subcommand};
use kade_server::terminfo::{Account, NAME, source};
use serde_json::json;
use std::io::{ErrorKind, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::{fs, io};

#[derive(Subcommand)]
pub(crate) enum Terminfo {
    /// Show what TERM a new terminal will use.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Install xterm-kade and include the SSH guard before existing settings.
    Setup {
        /// Install only the entry and leave SSH settings unchanged.
        #[arg(long)]
        entry_only: bool,
        #[command(flatten)]
        options: Options,
    },
    /// Remove the SSH guard. Leave the terminfo entry for existing terminals.
    Remove(Options),
    /// Print the terminfo source for tic.
    Show,
    /// Manage hosts where xterm-kade is installed.
    #[command(subcommand)]
    Host(ssh::Host),
}

#[derive(Args)]
pub(crate) struct Options {
    /// Preview changes without writing files or contacting other hosts.
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    json: bool,
}

impl Terminfo {
    pub(super) fn run(self) -> Result<()> {
        let (change, entry_only, options) = match self {
            Self::Status { json } => return status(&Account::locate()?, json),
            Self::Host(host) => return host.run(&Account::locate()?),
            Self::Setup {
                entry_only,
                options,
            } => (Change::Setup, entry_only, options),
            Self::Remove(options) => (Change::Remove, false, options),
            Self::Show => return Ok(io::stdout().write_all(source().as_bytes())?),
        };

        let account = Account::locate()?;
        let edits = if entry_only {
            Vec::new()
        } else {
            ssh::plan(&account, change)?
        };
        let mut changes = Vec::new();
        if change == Change::Setup {
            let entry = Entry::compile(&account)?;
            if entry.missing()? {
                changes.push(entry.path.clone());
                if !options.dry_run {
                    kade_paths::install_private(&entry.path, &entry.data)?;
                }
            }
        }
        for edit in edits {
            if edit.before != edit.after {
                changes.push(edit.path.clone());
                if !options.dry_run {
                    edit.apply()?;
                }
            }
        }

        if options.json {
            return print_api(
                &json!({"dry_run":options.dry_run,"changes":changes,"status":account.status()}),
            );
        }
        for path in changes {
            println!(
                "{}\t{}",
                if options.dry_run {
                    "Planned"
                } else {
                    "Changed"
                },
                path.display()
            );
        }
        status(&account, false)
    }
}

fn status(account: &Account, json: bool) -> Result<()> {
    let status = account.status();
    if json {
        print_api(&status)
    } else {
        println!("TERM={}\n{}", status.term, status.reason);
        Ok(())
    }
}

struct Entry {
    path: PathBuf,
    data: Vec<u8>,
}

impl Entry {
    fn compile(account: &Account) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let mut tic = Command::new("tic");
        tic.args(["-x", "-o"]).arg(temp.path()).arg("-");
        write_source(&mut tic).context("Install ncurses and check that tic is on PATH")?;
        for dir in ["x", "78"] {
            let entry = temp.path().join(dir).join(NAME);
            if entry.is_file() {
                return Ok(Self {
                    path: account.directory.join(dir).join(NAME),
                    data: fs::read(entry)?,
                });
            }
        }
        anyhow::bail!("tic did not create the {NAME} entry")
    }

    fn missing(&self) -> Result<bool> {
        match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.into()),
            Ok(meta) => {
                ensure!(
                    meta.is_file()
                        && meta.len() == self.data.len() as u64
                        && fs::read(&self.path)? == self.data,
                    "Preserved a different terminal entry at {}",
                    self.path.display()
                );
                Ok(false)
            }
        }
    }
}

fn write_source(command: &mut Command) -> Result<()> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .context("Missing terminfo input")?
        .write_all(source().as_bytes());
    let status = child.wait()?;
    ensure!(status.success(), "Could not install {NAME} ({status})");
    Ok(sent?)
}
