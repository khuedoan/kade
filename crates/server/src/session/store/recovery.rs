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
use kade_protocol::api::window::{MAX_HOSTED_TERMINALS, WindowView};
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
