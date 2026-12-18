mod plan;

use super::store::{Claim, Start, StartReceipt, WriterState};
use super::terminal::{PaneCommand, PendingPane};
use super::{Sessions, Workspace};
use crate::admission::Caller;
use crate::blocks::terminal::{ExitStatus, Job};
use crate::{Error, Result, shell};
use kade_protocol::api::block::{LaunchOptions, PaneTarget, Program, TerminalBinding};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::terminal::GridSize;
use kade_protocol::{RequestId, SessionId, WindowId};
use kade_session::terminal::Grid;
use kade_session::{SessionScope, StartConflict};
pub(super) use plan::SplitDestination;
use plan::{Placement, Plan};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) struct Launch {
    pub(crate) caller: Caller,
    pub(crate) id: RequestId,
    pub(crate) cwd: Option<Directory>,
    pub(crate) argv: Option<Program>,
    pub(crate) options: LaunchOptions,
}

/// A directory on a stalled filesystem must not hold the workspace lock. A
/// repeated launch returns its receipt even if the directory has since gone.
pub(crate) struct Directory {
    requested: String,
    pub(super) checked: Result<PathBuf>,
}

impl Directory {
    pub(crate) fn check(requested: String) -> Self {
        let path = Path::new(&requested);
        let checked = if path.is_absolute() {
            shell::check_directory(path)
                .map(|()| path.to_owned())
                .map_err(|source| Error::WorkingDirectory(path.to_owned(), source))
        } else {
            Err(Error::Unsupported("Expected an absolute working directory"))
        };
        Self { requested, checked }
    }
}

#[derive(Clone)]
pub(crate) struct RunReceipt {
    pub(crate) binding: TerminalBinding,
    pub(crate) exit: Arc<ExitStatus>,
}

impl Launch {
    fn claim<R: StartReceipt<Id = RequestId>>(&self, target: impl Serialize) -> Result<Claim<R>> {
        Claim::try_new(
            self.caller,
            self.id,
            (
                target,
                self.cwd.as_ref().map(|cwd| &cwd.requested),
                &self.argv,
                &self.options,
            ),
        )
    }

    fn command(self, job: Job, grid: Option<Grid>) -> Result<PaneCommand> {
        Ok(PaneCommand {
            grid,
            cwd: self.cwd.map(|cwd| cwd.checked).transpose()?,
            job: self.argv.map(|argv| (job, argv)),
            options: self.options,
        })
    }
}

pub(super) struct LaunchClaim {
    pub(super) terminal: TerminalBinding,
    pub(super) owner: Option<SessionId>,
    pub(super) window: Option<WindowId>,
}

impl WriterState {
    pub(super) fn check_new_window(
        &self,
        state: &Workspace,
        id: WindowId,
        scope: SessionScope,
        staged: usize,
    ) -> Result<()> {
        state.check_window_id(id)?;
        let mut pending = 0;
        let mut pending_in_scope = 0;
        for entry in self.launches().filter(|entry| entry.window.is_some()) {
            if entry.window == Some(id) {
                return Err(Error::Conflict("Window ID is already in use"));
            }
            pending += 1;
            pending_in_scope += usize::from(entry.owner == scope.id());
        }
        state.check_host_tab_slots(pending + staged, 1)?;
        state.check_tab_scope(scope, pending_in_scope + staged, 1)
    }

    pub(super) fn check_tab_scope(
        &self,
        state: &Workspace,
        scope: SessionScope,
        added: usize,
    ) -> Result<()> {
        let pending = self
            .launches()
            .filter(|entry| entry.window.is_some() && entry.owner == scope.id())
            .count();
        state.check_tab_scope(scope, pending, added)
    }

    pub(super) fn claim_terminal(
        &self,
        state: &Workspace,
        terminal: &TerminalBinding,
        scope: SessionScope,
        window: Option<WindowId>,
        staged: usize,
    ) -> Result<LaunchClaim> {
        if !state.settings.max_terminals.allows(
            state.blocks.terminal_count() + self.launches().count(),
            staged + 1,
        ) {
            return Err(Error::Limit("Workspace terminal"));
        }
        state.blocks.check_start(terminal)?;
        for entry in self.launches() {
            if entry.terminal.process.block == terminal.process.block {
                return Err(StartConflict::Block.into());
            }
            if entry.terminal.name == terminal.name
                || entry.terminal.process.process == terminal.process.process
            {
                return Err(StartConflict::Terminal.into());
            }
        }
        Ok(LaunchClaim {
            terminal: terminal.clone(),
            owner: scope.id(),
            window,
        })
    }
}

impl Sessions {
    pub(crate) fn launch_pane(
        self: &Arc<Self>,
        target: PaneTarget,
        request: Launch,
        grid: Option<Grid>,
    ) -> Result<PlacementReceipt> {
        self.acquire_pane(target, request, grid, Plan::acquire)
    }

    fn acquire_pane(
        self: &Arc<Self>,
        target: PaneTarget,
        request: Launch,
        grid: Option<Grid>,
        acquire: impl FnOnce(Plan<Placement>, &Arc<Self>) -> Result<(Placement, PendingPane)>,
    ) -> Result<PlacementReceipt> {
        let claim = request.claim((&target, grid.map(GridSize::encode)))?;
        let start = self.reserve_launch(&claim, |state, writer| {
            let command = request.command(Job::Foreground, grid)?;
            Plan::window(state, writer, target, command)
        })?;
        let (slot, plan) = match start {
            Start::Done(_) if grid.is_some() => return Err(Error::AlreadyLaunched),
            Start::Done(receipt) => return Ok(receipt),
            Start::New(slot, plan) => (slot, plan),
        };

        let (placement, pending) = acquire(plan, self)?;
        let receipt = slot.complete(
            |edit| placement.install(edit, &pending),
            |commit| PlacementReceipt {
                terminal: pending.binding().clone(),
                destination: commit.value,
                version: commit.version,
            },
        )?;
        pending.publish();
        Ok(receipt)
    }

    pub(crate) fn run_program(
        self: &Arc<Self>,
        session: Option<SessionId>,
        request: Launch,
    ) -> Result<RunReceipt> {
        let claim = request.claim(session)?;
        let start = self.reserve_launch(&claim, |state, writer| {
            let command = request.command(Job::Detached, None)?;
            Plan::program(state, writer, session, command)
        })?;
        let (slot, plan) = match start {
            Start::Done(receipt) => return Ok(receipt),
            Start::New(slot, plan) => (slot, plan),
        };

        let (placement, pending) = plan.acquire(self)?;
        let receipt = slot.complete(
            |edit| {
                if let Some(placement) = placement {
                    placement.install(edit, &pending)?;
                } else {
                    edit.register_pane(&pending, None)?;
                }
                Ok(RunReceipt {
                    binding: pending.binding().clone(),
                    exit: pending.process().exit_status(),
                })
            },
            |commit| commit.value,
        )?;
        pending.publish();
        Ok(receipt)
    }

    pub(crate) fn resolve_launch(
        &self,
        caller: Caller,
        id: RequestId,
        tab: WindowId,
        pane: &str,
    ) -> Result<PlacementReceipt> {
        let (state, receipt) = self.launch_receipt(caller, id)?;
        if receipt.destination.id != tab || receipt.terminal.name != pane {
            return Err(Error::Conflict("Launch target mismatch"));
        }
        let terminal = receipt.terminal;
        let destination = state
            .directory
            .window(tab)
            .filter(|entry| entry.layout.blocks.contains(&terminal.process.block))
            .ok_or(Error::Stale(
                "The original terminal is no longer in this tab",
            ))?;
        Ok(PlacementReceipt {
            destination: destination.clone(),
            version: state.version,
            terminal,
        })
    }
}

#[cfg(test)]
mod tests;
