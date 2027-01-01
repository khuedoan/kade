//! Save complete layouts. A failed startup must never publish a partial layout.

mod record;

use super::{Change, Edit, Sessions, StopCondition};
use crate::blocks::RestartableTunnel;
use crate::blocks::terminal::SHUTDOWN_TIMEOUT;
use crate::persistence::{self, Store};
use crate::programs::{DetectedProgram, RestartRules};
use crate::session::directory::SessionDirectory;
use crate::session::terminal::{PaneLaunch, working_directory};
use crate::session::{Workspace, windows};
use crate::shell::Startup;
use crate::{Error, Result, StartMode, shell};
use kade_protocol::api::block::MAX_SERVICES;
use kade_protocol::api::session::SessionView;
use kade_protocol::api::validation::{validate_focus, validate_windows};
use kade_protocol::api::window::{
    FileWindow, MAX_HOSTED_TERMINALS, WindowView, validate_file_windows,
};
use kade_protocol::names::valid_pane_label;
use kade_protocol::terminal::valid_name;
use kade_session::{BlockId, SessionId, WindowId};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use std::{mem, result, thread};

#[derive(Clone, Copy)]
pub(super) enum SaveReason {
    Checkpoint,
    Shutdown,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedWorkspace {
    version: u32,
    shells: Vec<SavedShell>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    file_windows: Vec<FileWindow>,
    #[serde(default, deserialize_with = "read_tunnels", skip_serializing)]
    tunnels: Option<Vec<SavedTunnel>>,
    windows: Vec<WindowView>,
    sessions: Vec<SessionView>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTunnel {
    block_id: BlockId,
    session: Option<SessionId>,
    tunnel: RestartableTunnel,
}

fn read_tunnels<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> result::Result<Option<Vec<SavedTunnel>>, D::Error> {
    Vec::deserialize(deserializer).map(Some)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedShell {
    block_id: BlockId,
    #[serde(skip_serializing_if = "Option::is_none")]
    detached_session: Option<SessionId>,
    name: String,
    #[serde(rename = "cwd")]
    directory_hint: Option<PathBuf>,
    scrollback: Option<String>,
    label: Option<String>,
    detected: Option<DetectedProgram>,
}

impl SavedWorkspace {
    fn capture(state: &Workspace, reason: SaveReason, rules: &RestartRules) -> Self {
        let deadline = (state.settings.restore_scrollback
            && matches!(reason, SaveReason::Shutdown))
        .then(|| Instant::now() + Duration::from_secs(2));
        let tunnels = state.blocks.services().filter_map(|(block_id, service)| {
            let session = service.scope.id();
            if session.is_some_and(|id| state.directory.session(id).is_none()) {
                return None;
            }
            Some(SavedTunnel {
                block_id,
                session,
                tunnel: service.value.restartable_tunnel()?,
            })
        });
        let mut saved = Self {
            version: record::LAYOUT_VERSION,
            tunnels: Some(tunnels.collect()),
            sessions: state.directory.sessions().cloned().collect(),
            ..Self::default()
        };

        let placed = placed_blocks(state.directory.windows());
        let mut visible = BTreeSet::new();
        for pane in state.blocks.listed() {
            let block_id = pane.binding.process.block;
            let session = &pane.value;
            let interactive = session.is_interactive();
            let is_placed = placed.contains(&block_id);
            if !interactive
                && (!is_placed
                    || session
                        .finished()
                        .is_some_and(|result| !result.keeps_pane()))
            {
                continue;
            }

            visible.insert(block_id);
            saved.shells.push(SavedShell {
                block_id,
                detached_session: pane.scope.id().filter(|_| !is_placed),
                scrollback: deadline
                    .filter(|_| interactive)
                    .and_then(|end| session.shutdown_scrollback(end)),
                directory_hint: session.directory().filter(|path| path.to_str().is_some()),
                name: pane.binding.name.clone(),
                label: pane.label.clone(),
                detected: match reason {
                    SaveReason::Shutdown if interactive => rules.detect(session.pid),
                    _ => None,
                },
            });
        }

        for entry in state.directory.windows() {
            if let Some(tab) = entry.layout.visible(|id| visible.contains(id)) {
                saved.windows.push(WindowView {
                    id: entry.id,
                    focus: entry.focus,
                    layout: tab,
                    session: entry.session,
                });
            }
        }

        if !state.file_windows.is_empty() {
            saved.version = record::FILE_LAYOUT_VERSION;
        }
        saved.file_windows.clone_from(&state.file_windows);
        for files in &mut saved.file_windows {
            files.retain_terminals(|id| visible.contains(id));
        }
        state.directory.reconcile_visible(&mut saved.windows);
        saved
    }

    fn load(store: Option<&Store>, initial: StartMode) -> Result<Self> {
        if let Some(record) = store.map(Store::load_workspace).transpose()?.flatten() {
            return Self::decode(record);
        }

        let block = BlockId(crate::fresh_id());
        let mut saved = Self {
            version: record::LAYOUT_VERSION,
            shells: vec![SavedShell {
                name: "main".into(),
                block_id: block,
                detached_session: None,
                label: None,
                directory_hint: None,
                scrollback: None,
                detected: None,
            }],
            ..Self::default()
        };

        if matches!(initial, StartMode::Session | StartMode::Desktop) {
            let id = SessionId(crate::fresh_id());
            let name = SessionView::generated_name(id, [])
                .ok_or(Error::Saved("No initial session name"))?;
            saved.windows.push(windows::window(
                WindowId(crate::fresh_id()),
                block,
                Some(id),
                "Main".into(),
            ));
            saved.sessions.push(SessionView { id, name });
            saved.windows[0].focus.is_active = true;
        }
        Ok(saved)
    }

    fn accepts_tunnel_owner(&self, owner: Option<SessionId>) -> bool {
        owner.is_none_or(|id| self.sessions.iter().any(|session| session.id == id))
    }

    fn validate(&self) -> Result<()> {
        if self.shells.len() > MAX_HOSTED_TERMINALS {
            return Err(Error::Saved("Too many saved terminals"));
        }
        let mut blocks = BTreeSet::new();
        let mut names = BTreeSet::new();
        for shell in &self.shells {
            if !blocks.insert(shell.block_id)
                || !valid_name(&shell.name)
                || !names.insert(shell.name.as_str())
            {
                return Err(Error::Saved("Invalid or duplicate saved shell"));
            }
            if !valid_pane_label(shell.label.as_deref()) {
                return Err(Error::Saved("Invalid saved pane label"));
            }
        }
        validate_windows(&self.sessions, &self.windows, |id| blocks.contains(id))?;
        validate_focus(&self.windows)?;
        validate_file_windows(&self.file_windows, &self.windows, |id| {
            blocks.contains(id) || self.tunnels.iter().flatten().any(|t| t.block_id == *id)
        })?;
        if self
            .file_windows
            .iter()
            .any(|files| !self.accepts_tunnel_owner(files.session))
        {
            return Err(Error::Saved("Invalid file window owner"));
        }
        let placed = placed_blocks(self.windows.iter());
        for shell in &self.shells {
            if let Some(owner) = shell.detached_session
                && (placed.contains(&shell.block_id)
                    || !self.sessions.iter().any(|session| session.id == owner))
            {
                return Err(Error::Saved("Invalid detached block owner"));
            }
        }

        let tunnels = self.tunnels.as_deref().unwrap_or_default();
        if tunnels.len() > MAX_SERVICES {
            return Err(Error::Saved("Too many saved tunnels"));
        }
        let mut listener_ports = BTreeSet::new();
        for tunnel in tunnels {
            if !blocks.insert(tunnel.block_id) {
                return Err(Error::Saved("Duplicate saved block ID"));
            }
            if !self.accepts_tunnel_owner(tunnel.session) {
                return Err(Error::Saved("Invalid saved tunnel owner"));
            }
            if let RestartableTunnel::Listen { port } = tunnel.tunnel
                && !listener_ports.insert(port)
            {
                return Err(Error::Saved("Duplicate saved listener port"));
            }
        }
        Ok(())
    }
}

fn placed_blocks<'a>(windows: impl Iterator<Item = &'a WindowView>) -> BTreeSet<BlockId> {
    windows
        .flat_map(|entry| entry.layout.blocks.iter().copied())
        .collect()
}

fn directory_available(block: BlockId, path: &Path) -> bool {
    let Err(error) = shell::check_directory(path) else {
        return true;
    };
    tracing::warn!(
        %block,
        kind = ?error.kind(),
        os_code = ?error.raw_os_error(),
        "Cannot enter a saved pane directory"
    );
    false
}

impl Sessions {
    pub(crate) fn restore(self: &Arc<Self>, initial: StartMode, startup: &Startup) -> Result<()> {
        let mut saved = SavedWorkspace::load(self.store.as_ref(), initial)?;
        saved.validate()?;

        let mut recovered = Workspace::new(self.epoch, Arc::clone(&self.read().settings));
        for tunnel in saved.tunnels.as_deref().unwrap_or_default() {
            let service = tunnel.tunnel.restore(tunnel.block_id);
            recovered
                .blocks
                .insert_service(tunnel.block_id, tunnel.session.into(), service)?;
        }

        let detected = saved
            .shells
            .iter_mut()
            .filter_map(|shell| Some((shell.block_id, shell.detected.take()?)))
            .collect::<BTreeMap<_, _>>();

        if let Some(store) = &self.store {
            let blocks = saved
                .shells
                .iter()
                .map(|shell| shell.block_id)
                .collect::<Vec<_>>();
            store.retain_hints(&blocks)?;

            if !detected.is_empty() {
                store.save_workspace(&saved.encode()?)?;
            }
        }

        let mut pending = Vec::with_capacity(saved.shells.len());
        for shell in mem::take(&mut saved.shells) {
            let tab = saved
                .windows
                .iter()
                .find(|entry| entry.layout.blocks.contains(&shell.block_id));
            let owner = tab.map_or(shell.detached_session, |window| window.session);

            let restore = || -> Result<()> {
                let use_saved_directory = shell
                    .directory_hint
                    .as_deref()
                    .is_none_or(|path| directory_available(shell.block_id, path));
                let cwd = shell.directory_hint.filter(|_| use_saved_directory);

                let restart = {
                    let restart = match &self.store {
                        Some(store) => store.take_command(shell.block_id, startup, || {
                            detected
                                .get(&shell.block_id)
                                .and_then(|saved| self.rules.command(saved))
                        })?,
                        None => None,
                    };
                    restart.filter(|command| {
                        use_saved_directory
                            && command.get_cwd().map(Path::new).is_none_or(|path| {
                                cwd.as_deref() == Some(path)
                                    || directory_available(shell.block_id, path)
                            })
                    })
                };

                let launch = PaneLaunch::restore(
                    self.epoch,
                    shell.block_id,
                    shell.name.clone(),
                    cwd,
                    shell.label,
                    shell
                        .scrollback
                        .filter(|_| recovered.settings.restore_scrollback),
                );
                recovered.blocks.check_start(launch.binding())?;
                let pane = self.start_pane(launch, owner.into(), restart)?;
                pane.register(&mut recovered.blocks, None)?;
                pending.push(pane);
                Ok(())
            };
            if let Err(error) = restore() {
                self.stopping.store(true, Ordering::Relaxed);

                let name = tab.map_or(shell.name.as_str(), |entry| entry.layout.name.as_str());
                return Err(Error::RestoreShell {
                    name: name.to_owned(),
                    pane: shell.name,
                    source: Box::new(error),
                });
            }
        }

        recovered.file_windows = saved.file_windows;
        for files in &mut recovered.file_windows {
            files.revision = 1;
        }
        recovered.directory = SessionDirectory::from_saved(saved.sessions, saved.windows);
        self.transact(|edit, _| {
            edit.draft = Arc::new(recovered);
            edit.stage(Change::Checkpoint);
            Ok(())
        })?;
        for pane in pending {
            pane.publish();
        }
        Ok(())
    }

    pub(crate) fn try_stop(&self, condition: StopCondition) -> Result<bool> {
        let Some(writer) = self.try_writer() else {
            return Ok(false);
        };
        let state = self.read();
        if !matches!(condition, StopCondition::Confirmed)
            && (!state.blocks.is_empty()
                || !state.directory.is_empty()
                || !state.undo.is_empty()
                || writer.creating() != 0
                || writer.launches().next().is_some()
                || writer.services.claims().len() != 0
                || matches!(condition, StopCondition::IdleForUpdate) && !state.completed.is_empty())
        {
            return Ok(false);
        }
        if let Some(store) = &self.store {
            let record =
                SavedWorkspace::capture(&state, SaveReason::Shutdown, &self.rules).encode()?;
            self.directories.try_finish(store, &record)?;
        }
        self.stopping.store(true, Ordering::Relaxed);
        drop(writer);
        Ok(true)
    }

    pub(crate) fn prepare_shutdown(&self) -> Result<()> {
        let writer = self.writer();
        self.persist(&self.read(), SaveReason::Shutdown)?;
        self.stopping.store(true, Ordering::Relaxed);
        drop(writer);
        Ok(())
    }

    pub(crate) fn shutdown(&self, saved: bool) {
        self.stopping.store(true, Ordering::Relaxed);
        let (shells, previous) = {
            let _writer = self.writer();
            let mut edit = Edit::new(self.read());
            let state = edit.state_mut();
            if !saved && let Err(error) = self.persist(state, SaveReason::Shutdown) {
                error.log_save_failure("Cannot save workspace at shutdown");
            }
            state.release_services(None);
            if let Some(store) = &self.store
                && let Err(error) = store.clear_finished_hints()
            {
                tracing::warn!(reason = error.as_ref(), "Cannot check restart reports");
            }

            let shells: Vec<_> = state
                .blocks
                .terminals()
                .map(|terminal| Arc::clone(&terminal.value))
                .collect();
            (shells, self.publish(edit.draft, Vec::new()))
        };
        drop(previous);
        for shell in shells {
            shell.stop();
        }

        let _wait = self
            .storage
            .changed
            .wait_timeout_while(self.published(), SHUTDOWN_TIMEOUT, |published| {
                !published.current.blocks.is_empty()
            })
            .expect("wait for shells to stop");
    }

    pub(super) fn persist(&self, state: &Workspace, reason: SaveReason) -> persistence::Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let saved = SavedWorkspace::capture(state, reason, &self.rules);
        let snapshot = saved.encode()?;
        let shells = saved.shells.into_iter().filter_map(|shell| {
            let terminal = state.blocks.terminal(shell.block_id)?;
            Some((Arc::downgrade(&terminal.value), shell.directory_hint))
        });
        self.directories.save_workspace(store, &snapshot, shells)
    }

    pub(super) fn checkpoint(&self, state: &Workspace) {
        if !self.stopping.load(Ordering::Relaxed)
            && let Err(error) = self.persist(state, SaveReason::Checkpoint)
        {
            error.log_save_failure("Cannot checkpoint workspace");
        }
    }
}

impl Sessions {
    pub(crate) fn watch_directories(&self) {
        let Some(store) = &self.store else {
            return;
        };
        let mut pending = false;
        loop {
            thread::sleep(Duration::from_secs(1));
            if self.stopping.load(Ordering::Relaxed) {
                return;
            }

            let deletions = store.retry_deletions();
            if !pending && let Err(error) = &deletions {
                tracing::warn!(
                    reason = error.as_ref(),
                    "Cannot save pending restart deletions"
                );
            }
            pending = deletions.is_err();

            if let Err(error) = self.directories.refresh(
                |shell| shell.upgrade().as_deref().and_then(working_directory),
                |changes| store.save_directories(changes),
            ) {
                tracing::warn!(reason = error.as_ref(), "Cannot save shell directories");
            }
        }
    }
}
