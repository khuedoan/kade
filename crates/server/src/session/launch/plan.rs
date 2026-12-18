//! Validate the target twice. The window may move or close while the PTY starts.

use super::LaunchClaim;
use crate::blocks::terminal::TerminalProcess;
use crate::session::store::{Edit, WriterState};
use crate::session::terminal::{
    LaunchFocus, PaneCommand, PaneLaunch, PendingPane, inherited_directory,
};
use crate::session::windows::SplitGuard;
use crate::session::{Sessions, Workspace, focus};
use crate::{Error, Result};
use kade_protocol::api::block::{PaneSplit, PaneTarget};
use kade_protocol::api::window::{TiledLayout, WindowView};
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use kade_session::SessionScope;
use std::sync::Arc;

pub(super) enum Placement {
    NewWindow(WindowId),
    Split(SplitDestination),
}

pub(in crate::session) struct SplitDestination {
    target: PaneSplit,
    guard: SplitGuard,
}

pub(super) struct Plan<D> {
    pane: Pane,
    destination: D,
}

struct Pane {
    scope: SessionScope,
    launch: PaneLaunch,
    inherit: Option<Arc<TerminalProcess>>,
}

impl Plan<Option<Placement>> {
    pub(super) fn program(
        state: &Workspace,
        writer: &WriterState,
        session: Option<SessionId>,
        command: PaneCommand,
    ) -> Result<(LaunchClaim, Self)> {
        if command.options.focus == Some(true) {
            let target = PaneTarget::NewWindow {
                id: WindowId(crate::fresh_id()),
                session,
                inherit_from: None,
            };
            let (claim, plan) = Plan::window(state, writer, target, command)?;
            return Ok((
                claim,
                Self {
                    pane: plan.pane,
                    destination: Some(plan.destination),
                },
            ));
        }

        state.check_session(session)?;
        let prefix = if command.job.is_some() {
            "job"
        } else {
            "shell"
        };
        let name = format!("{prefix}-{}", uuid::Uuid::new_v4().simple());
        let pane = Pane {
            launch: command.bind(state.version.epoch, name)?,
            scope: session.into(),
            inherit: None,
        };
        let claim = writer.claim_terminal(state, pane.launch.binding(), pane.scope, None, 0)?;
        Ok((
            claim,
            Self {
                pane,
                destination: None,
            },
        ))
    }
}

impl Plan<Placement> {
    pub(super) fn window(
        state: &Workspace,
        writer: &WriterState,
        target: PaneTarget,
        command: PaneCommand,
    ) -> Result<(LaunchClaim, Self)> {
        let plan = match target {
            PaneTarget::NewWindow {
                id,
                session,
                inherit_from,
            } => {
                state.check_session(session)?;
                writer.check_new_window(state, id, session.into(), 0)?;
                let inherit = if command.cwd.is_none() {
                    state.directory_source(session, inherit_from)?
                } else {
                    None
                };
                let pane = Pane {
                    launch: command.bind(state.version.epoch, format!("shell-{id}"))?,
                    scope: session.into(),
                    inherit,
                };
                Self {
                    pane,
                    destination: Placement::NewWindow(id),
                }
            }
            PaneTarget::Split(split) => {
                let launch = command.bind(state.version.epoch, split.pane.clone())?;
                let (destination, scope) = SplitDestination::prepare(
                    state,
                    split,
                    &TiledLayout::Pane { pane: 0 },
                    &[launch.binding().process.block],
                )?;
                let pane = Pane {
                    scope,
                    inherit: Some(Arc::clone(
                        &state.visible_terminal(destination.anchor())?.value,
                    )),
                    launch,
                };
                Self {
                    pane,
                    destination: Placement::Split(destination),
                }
            }
        };
        let window = match plan.destination {
            Placement::NewWindow(id) => Some(id),
            Placement::Split(_) => None,
        };
        let claim = writer.claim_terminal(
            state,
            plan.pane.launch.binding(),
            plan.pane.scope,
            window,
            0,
        )?;
        Ok((claim, plan))
    }
}

impl Placement {
    pub(super) fn install(self, edit: &mut Edit, pane: &PendingPane) -> Result<WindowView> {
        let state = edit.state();
        let block = pane.binding().process.block;
        let owner = pane.scope().id();
        let select = match pane.focus() {
            LaunchFocus::Request | LaunchFocus::Attached => true,
            LaunchFocus::NewWindow => matches!(self, Self::NewWindow(_)),
            LaunchFocus::Preserve => false,
        };
        let (mut entries, index, after) = match self {
            Self::NewWindow(id) => {
                state.check_window_id(id)?;
                state.check_host_tab_slots(0, 1)?;
                state.check_tab_scope(owner.into(), 0, 1)?;
                let mut entries = state.directory.to_vec();
                let index = entries.len();
                entries.push(state.new_window(id, block, owner));
                (entries, index, None)
            }
            Self::Split(destination) => {
                let mut entries = state.directory.to_vec();
                let index = destination.apply(
                    state,
                    &mut entries,
                    &TiledLayout::Pane { pane: 0 },
                    &[block],
                )?;
                (entries, index, Some(destination.anchor().block))
            }
        };
        if select {
            focus::select(&mut entries, index, block, false);
        }
        let id = entries[index].id;
        edit.place_pane(pane, after, id, entries)
    }
}

impl<D> Plan<D> {
    pub(super) fn acquire(self, server: &Arc<Sessions>) -> Result<(D, PendingPane)> {
        let Pane {
            scope,
            mut launch,
            inherit,
        } = self.pane;
        if launch.needs_directory() {
            let cwd = inherit.as_deref().and_then(inherited_directory);
            launch.inherit_directory(cwd.as_deref());
        }
        let pending = server.start_pane(launch, scope, None)?;
        Ok((self.destination, pending))
    }
}

impl SplitDestination {
    pub(in crate::session) fn prepare(
        state: &Workspace,
        target: PaneSplit,
        tree: &TiledLayout,
        blocks: &[BlockId],
    ) -> Result<(Self, SessionScope)> {
        let prepared = state.split_window(&target, tree, blocks)?;
        let scope = prepared.window.session.into();
        Ok((
            Self {
                target,
                guard: prepared.guard,
            },
            scope,
        ))
    }

    pub(in crate::session) const fn anchor(&self) -> ProcessRef {
        self.target.anchor.primary()
    }

    pub(in crate::session) fn apply(
        &self,
        state: &Workspace,
        entries: &mut [WindowView],
        tree: &TiledLayout,
        blocks: &[BlockId],
    ) -> Result<usize> {
        let prepared = state.split_window(&self.target, tree, blocks)?;
        self.guard.check(&prepared.guard)?;
        let index = state
            .directory
            .window_index(self.target.id)
            .ok_or(Error::Missing("window"))?;
        entries[index] = prepared.window;
        Ok(index)
    }
}
