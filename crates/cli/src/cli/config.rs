//! Check the caller's file or ask the local host to reload its own file.

use super::server::local::Workspace;
use super::{Selector, print_api, require_local, socket_path};
use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use kade_config::Config;
use kade_protocol::update::{ConfigReload, ReloadOutcome};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(crate) enum ConfigCommand {
    /// Check a local Lua file and its shortcuts without connecting to a host.
    ///
    /// With no FILE, use the local config.lua or the defaults if it is absent.
    /// An explicit FILE must exist. Checking a file does not apply it.
    Check {
        /// Use this file instead of the local config.lua.
        file: Option<PathBuf>,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Ask the running local host to read its own config.lua again.
    ///
    /// Existing terminals and Undo deadlines stay unchanged. If the host cannot
    /// load the file, it keeps the previous settings. The generation counts file
    /// reads since startup, including failed reads.
    Reload {
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
}

impl ConfigCommand {
    pub(super) fn run(self, server: Option<Selector>) -> Result<()> {
        match self {
            Self::Check { file, json } => {
                require_local(server.as_ref(), "config check")?;
                check(file, json)
            }
            Self::Reload { json } => {
                require_local(Selector::selected(server)?.as_ref(), "config reload")?;
                let report = Workspace::try_new(socket_path()?)?.reload()?;
                print_reload(&report, json)
            }
        }
    }
}

fn check(file: Option<PathBuf>, json: bool) -> Result<()> {
    let explicit = file.is_some();
    let path = match file {
        Some(path) => path,
        None => kade_paths::config()?.join("config.lua"),
    };
    let result = match Config::load_for_host(&path) {
        Ok(None) if explicit => Err(anyhow!("File not found: {}", path.display())),
        Ok(config) => Ok(config),
        Err(error) => Err(error.into()),
    };
    let config = match result {
        Ok(config) => config,
        Err(error) => {
            if json {
                print_api(&json!({
                    "path": path.to_string_lossy(),
                    "exists": path.try_exists().ok(),
                    "diagnostics": [format!("{error:#}")],
                }))?;
            }
            return Err(error);
        }
    };
    let exists = config.is_some();
    let config = config.unwrap_or_default();
    let workspace = &config.workspace;
    let settings = BTreeMap::from([
        ("max_sessions", json!(workspace.max_sessions)),
        ("max_tabs", json!(workspace.max_tabs)),
        (
            "max_tabs_per_session",
            json!(workspace.max_tabs_per_session),
        ),
        ("max_terminals", json!(workspace.max_terminals)),
        ("split_policy", json!(workspace.split_policy())),
        ("undo_seconds", json!(workspace.undo_seconds)),
        ("restore_scrollback", json!(workspace.restore_scrollback)),
        (
            "has_initial_directory",
            json!(config.terminal.initial_directory.is_some()),
        ),
        (
            "has_startup_command",
            json!(config.terminal.startup_command.is_some()),
        ),
    ]);
    if json {
        return print_api(&json!({
            "path": path.to_string_lossy(),
            "exists": exists,
            "settings": settings,
            "diagnostics": [],
        }));
    }

    if exists {
        println!("Valid configuration in {}", path.display());
    } else {
        println!("No file at {}. Using defaults.", path.display());
    }
    for (name, value) in settings {
        println!("{name} = {value}");
    }
    Ok(())
}

fn print_reload(report: &ConfigReload, json: bool) -> Result<()> {
    if json {
        print_api(report)?;
    } else {
        println!("Host configuration generation {}", report.generation);
    }
    match report.outcome {
        ReloadOutcome::Applied => Ok(()),
        ReloadOutcome::Invalid => {
            bail!(
                "Cannot load config.lua. The host kept its previous settings. Run `kade config check` on the host"
            )
        }
        ReloadOutcome::Busy => bail!("The host is busy. Retry `kade config reload`"),
    }
}
