//! Read the same host catalog and terminal list that the command line displays.

use super::{PaneShell, Rig};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::PaneControlStatus;
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use nix::unistd::Pid;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) struct HostTerminal {
    pub(super) name: String,
    pub(super) pid: Pid,
    pub(super) attachments: usize,
}

pub(super) fn terminal_rows(output: &str) -> Result<Vec<HostTerminal>> {
    let mut rows = output.lines();
    ensure!(
        rows.next() == Some("name\tpid\tattachments"),
        "Unexpected terminal list header"
    );

    rows.map(|row| {
        let (name, rest) = row.split_once('\t').context("Missing terminal PID")?;
        let (pid, count) = rest.split_once('\t').context("Missing attachment count")?;

        Ok(HostTerminal {
            name: name.to_owned(),
            pid: super::parse_pid(pid)?,
            attachments: count.parse()?,
        })
    })
    .collect()
}

pub(super) fn terminal_name(snapshot: &WorkspaceSnapshot, block: BlockId) -> Result<&str> {
    let terminal = snapshot
        .catalog
        .terminal(block)
        .context("missing terminal block")?;
    Ok(&terminal.name)
}

impl Rig {
    pub(super) fn terminal_name(&self, block: BlockId) -> Result<String> {
        let snapshot = serde_json::from_str(&self.cli(&["api", "catalog"])?)?;
        Ok(terminal_name(&snapshot, block)?.to_owned())
    }

    pub(super) fn control_status(&self) -> Result<PaneControlStatus> {
        Ok(serde_json::from_str(
            &self.cli(&["block", "control", "main", "status"])?,
        )?)
    }

    /// Commands go to the test host if there is one, and to this computer otherwise.
    pub(super) fn kade(&self) -> Result<Command> {
        let mut command = self.display.cmd(fixture::bin("kade")?);
        if self.host.is_some() {
            command.env("KADE_SOCKET", self.endpoint());
        }
        Ok(command)
    }

    pub(super) fn cli(&self, args: &[&str]) -> Result<String> {
        fixture::text(self.kade()?.args(args))
    }

    pub(super) fn terminals(&self) -> Result<Vec<HostTerminal>> {
        terminal_rows(&self.cli(&["terminals"])?)
    }

    pub(super) fn attached_shell(&self) -> Result<Pid> {
        fixture::wait("desktop attaches to the shell", WAIT, || {
            Ok(self
                .terminals()?
                .into_iter()
                .find(|row| row.attachments == 1)
                .map(|row| row.pid))
        })
    }

    pub(super) fn viewers(&self) -> Result<BTreeMap<Pid, usize>> {
        Ok(self
            .terminals()?
            .into_iter()
            .map(|row| (row.pid, row.attachments))
            .collect())
    }

    fn rows<T: DeserializeOwned>(&self, args: &[&str]) -> Result<Vec<T>> {
        self.cli(args)?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }

    pub(super) fn host_tabs(&self) -> Result<Vec<WindowView>> {
        self.rows(&["window", "list"])
    }

    pub(super) fn session_tabs(&self, name: &str) -> Result<Vec<WindowView>> {
        self.rows(&["window", "list", "--session", name])
    }

    pub(super) fn host_sessions(&self) -> Result<Vec<SessionView>> {
        self.rows(&["session", "list"])
    }

    pub(super) fn session_tab(&self, name: &str) -> Result<WindowView> {
        Ok(serde_json::from_str(&self.cli(&[
            "window",
            "new",
            "--focus=false",
            "--session",
            name,
        ])?)?)
    }

    #[track_caller]
    pub(super) fn tab_shell(&self, tab: &WindowView) -> Result<PaneShell> {
        let shell = self.pane_shell(&format!(
            "the selected shell in tab {} accepts input",
            tab.id
        ))?;
        assert_eq!(shell.block, tab.layout.blocks[0]);
        Ok(shell)
    }

    /// The desktop opens a tab in each new session. Another client can create an empty one.
    pub(super) fn create_empty_session(&self, name: &str) -> Result<SessionId> {
        self.cli(&["session", "new", name])?;
        let session = self
            .host_sessions()?
            .into_iter()
            .find(|session| session.name == name)
            .context("Missing the new session")?;

        let window = self.display.windows()?.pop().context("Missing window")?.id;
        self.pick_session(window, name)?;
        fixture::until("desktop selects the new session", || {
            self.saved_view(|view| view.preferences.session_scope == Some(session.id))
        })?;
        Ok(session.id)
    }

    pub(super) fn wait_for_tabs(&self, count: usize) -> Result<()> {
        fixture::until(&format!("the client saves {count} tabs"), || {
            self.saved_view(|view| view.tab_count() == count)
        })
    }

    pub(super) fn saved_layout(&self) -> Result<PathBuf> {
        let directory = self.path("state/kade/desktop");
        fixture::wait("the desktop saves its layout", WAIT, || {
            if !directory.try_exists()? {
                return Ok(None);
            }

            let mut paths = super::collect_files(&directory, "json")?;
            ensure!(
                paths.len() <= 1,
                "Expected one desktop snapshot, found {paths:?}"
            );
            Ok(paths.pop())
        })
    }

    pub(super) fn saved_view(&self, matches: impl Fn(&View) -> bool) -> Result<bool> {
        for path in super::collect_files(&self.path("state/kade/desktop"), "json")? {
            if matches(&View::read(&path)?) {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

#[derive(serde::Deserialize)]
pub(super) struct SavedPreferences {
    pub(super) session_scope: Option<SessionId>,
    pub(super) sidebar_width: Option<i32>,
}

#[derive(serde::Deserialize)]
pub(super) struct View {
    pub(super) preferences: SavedPreferences,
    pub(super) structure: WorkspaceSnapshot,
    tabs: Vec<SavedTab>,
    active: Option<WindowId>,
}

#[derive(serde::Deserialize)]
struct SavedTab {
    id: WindowId,
    muted: bool,
    unread: bool,
}

impl View {
    pub(super) fn read(path: &Path) -> Result<Self> {
        #[derive(serde::Deserialize)]
        struct Snapshot {
            state: View,
        }
        Ok(serde_json::from_slice::<Snapshot>(&fs::read(path)?)?.state)
    }

    pub(super) const fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(super) const fn active_tab(&self) -> Option<WindowId> {
        self.active
    }

    /// The session that contains a tab, by its position in the window.
    pub(super) fn session(&self, tab: usize) -> Option<&SessionView> {
        let id = self.host_tab(tab)?;
        let session = self
            .structure
            .windows
            .iter()
            .find(|w| w.id == id)?
            .session?;
        self.structure
            .catalog
            .sessions
            .iter()
            .find(|entry| entry.id == session)
    }

    pub(super) fn tab_flags(&self) -> impl Iterator<Item = (bool, bool)> {
        self.tabs.iter().map(|tab| (tab.muted, tab.unread))
    }

    pub(super) fn host_tab(&self, index: usize) -> Option<WindowId> {
        Some(self.tabs.get(index)?.id)
    }

    pub(super) fn has_tab(&self, name: &str) -> bool {
        self.structure
            .windows
            .iter()
            .any(|w| w.layout.name == name && self.tabs.iter().any(|t| t.id == w.id))
    }

    pub(super) fn process(&self, name: &str) -> Option<ProcessRef> {
        let process = self.structure.catalog.process(name)?;
        self.contains_block(process.block).then_some(process)
    }

    pub(super) fn contains_block(&self, block: BlockId) -> bool {
        self.structure
            .windows
            .iter()
            .any(|w| w.layout.blocks.contains(&block) && self.tabs.iter().any(|t| t.id == w.id))
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.process(name).is_some()
    }
}
