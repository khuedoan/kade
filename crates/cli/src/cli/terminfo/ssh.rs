//! Keep SSH host exceptions in the guard itself. Only a successful remote install adds an alias.

use super::super::setup::{Change, Edit, read};
use super::{Options, print_api, write_source};
use anyhow::{Context as _, Result, ensure};
use clap::Subcommand;
use kade_client::pairing::ssh;
use kade_server::terminfo::{Account, NAME, guard};
use kade_transport::policy::{DevicePolicy, Feature};
use serde_json::json;
use std::fs;
use std::process::Command;

#[derive(Subcommand)]
pub(crate) enum Host {
    /// Install the terminal entry through SSH and remember the host alias.
    Install {
        destination: String,
        #[command(flatten)]
        options: Options,
    },
    /// Stop advertising xterm-kade for this alias.
    Forget {
        destination: String,
        #[command(flatten)]
        options: Options,
    },
    /// List aliases with a confirmed installation.
    List {
        #[arg(long)]
        json: bool,
    },
}

impl Host {
    pub(super) fn run(self, account: &Account) -> Result<()> {
        let mut hosts = account.hosts()?.context("Run kade terminfo setup first")?;
        let (destination, install, options) = match self {
            Self::Install {
                destination,
                options,
            } => (destination, true, options),
            Self::Forget {
                destination,
                options,
            } => (destination, false, options),
            Self::List { json } => {
                if json {
                    return print_api(&hosts);
                }
                for host in hosts {
                    println!("{host}");
                }
                return Ok(());
            }
        };
        ensure!(account.included(), "Run kade terminfo setup first");
        let host = ssh::destination(&destination)?.to_ascii_lowercase();
        let before = guard(&hosts)?;
        if install {
            hosts.insert(host.clone());
        } else {
            hosts.remove(&host);
        }
        let after = guard(&hosts)?;
        if !options.dry_run {
            if install {
                DevicePolicy::load()?.require(Feature::RemoteAccess)?;
                let mut command = Command::new("ssh");
                command.args(["-T","-o","ClearAllForwardings=yes","-o","ForwardAgent=no","--",&destination])
                    .arg(r#"umask 077 && mkdir -p "$HOME/.terminfo" && tic -x -o "$HOME/.terminfo" -"#);
                write_source(&mut command).context("SSH terminfo installation failed")?;
            }
            Edit {
                path: account.guard.clone(),
                before: Some(before),
                after: Some(after),
            }
            .apply()?;
        }
        if options.json {
            return print_api(&json!({"host":host,"advertise":install,"dry_run":options.dry_run}));
        }
        let action = if install { "Install" } else { "Forget" };
        println!("{action}\t{host}");
        Ok(())
    }
}

pub(super) fn plan(account: &Account, change: Change) -> Result<Vec<Edit>> {
    let hosts = account.hosts()?.unwrap_or_default();
    let rule = guard(&hosts)?;
    let guard = Edit::owned(account.guard.clone(), rule.clone(), change)?;
    let include = account
        .include()
        .context("The Kade config path contains an SSH expansion or control character")?;
    let before = read(&account.ssh)?;
    let config = before.as_deref().unwrap_or_default();
    let rest = config.strip_prefix(&include).unwrap_or(config);
    ensure!(
        !rest.contains(&include),
        "Preserved a Kade Include outside the start of SSH configuration"
    );
    let after = match change {
        Change::Setup => {
            validate(&rule)?;
            Some(format!("{include}{rest}"))
        }
        Change::Remove if rest == config => before.clone(),
        Change::Remove => Some(rest.to_owned()),
    };
    let ssh = Edit {
        path: account.ssh.clone(),
        before,
        after,
    };
    Ok(match change {
        Change::Setup => vec![guard, ssh],
        Change::Remove => vec![ssh, guard],
    })
}

fn validate(rule: &str) -> Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    fs::write(file.path(), rule)?;
    let output = Command::new("ssh")
        .env("TERM", NAME)
        .args(["-G", "-F"])
        .arg(file.path())
        .arg("kade-test.invalid")
        .output()
        .context("Install OpenSSH for the SSH guard")?;
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line == "setenv TERM=xterm-256color"),
        "SSH cannot apply the terminal guard. Check OpenSSH support for Match and SetEnv."
    );
    Ok(())
}
