//! Start complete terminal layouts in one durable edit.

use super::launch::{Directory, LaunchClaim, SplitDestination};
use super::store::{Claim, Edit, Start, WriterState};
use super::terminal::{LaunchFocus, PaneCommand, PaneLaunch, PendingPane, inherited_directory};
use super::{Sessions, Workspace, focus};
use crate::admission::Caller;
use crate::blocks::terminal::{Job, TerminalProcess};
use crate::{Error, Result, fresh_id};
use kade_protocol::api::block::PaneSplit;
use kade_protocol::api::session::{
    InitialLayout, InitialPane, InitialWindow, InitialWindowReceipt, SessionCreateReceipt,
};
use kade_protocol::api::window::{
    MAX_HOSTED_WINDOWS, MAX_PANES_PER_WINDOW, TiledLayout, WindowBuildReceipt, WindowFocus,
    WindowLayout, WindowView,
};
use kade_protocol::names::{next_tab_name, valid_tab_name};
use kade_protocol::{BlockId, BootId, ProcessRef, RequestId, SessionId, WindowId};
use kade_session::SessionScope;
use serde::Serialize;
use std::collections::BTreeSet;
use std::iter;
use std::path::Path;
use std::sync::Arc;

#[derive(Serialize)]
pub(crate) enum BuildTarget {
    New {
        scope: SessionScope,
        window: InitialWindow,
        inherit_from: Option<ProcessRef>,
    },
    Split {
        target: PaneSplit,
        layout: InitialLayout,
    },
}

struct WindowPlan<P> {
    destination: NewWindow,
    layout: LayoutPlan<P>,
}

struct NewWindow {
    id: WindowId,
    name: Option<String>,
}

enum BuildDestination {
    New(NewWindow),
    Split(SplitDestination),
}

struct BuildPlan {
    destination: BuildDestination,
    layout: LayoutPlan<PaneLaunch>,
    scope: SessionScope,
    source: Option<Arc<TerminalProcess>>,
}

struct LayoutPlan<P> {
    tree: TiledLayout,
    first: P,
    additional: Vec<P>,
}

impl<P> LayoutPlan<P> {
    fn panes(&self) -> impl DoubleEndedIterator<Item = &P> {
        iter::once(&self.first).chain(&self.additional)
    }
}

impl WindowPlan<PaneLaunch> {
    fn try_new(boot: BootId, window: InitialWindow) -> Result<Self> {
        let (id, name, layout) = match window {
            InitialWindow::Terminal {
                id,
                name,
                cwd,
                argv,
                options,
            } => (
                id,
                name,
                InitialLayout::Pane(InitialPane { cwd, argv, options }),
            ),
            InitialWindow::Layout { id, name, layout } => (id, name, layout),
        };
        let id = id.unwrap_or_else(|| WindowId(fresh_id()));
        if name.as_deref().is_some_and(|name| !valid_tab_name(name)) {
            return Err(Error::Invalid("tab name"));
        }
        Ok(Self {
            destination: NewWindow { id, name },
            layout: LayoutPlan::bind(boot, &format!("shell-{id}"), layout)?,
        })
    }

    fn acquire(
        self,
        scope: SessionScope,
        acquire: &mut impl FnMut(PaneLaunch, SessionScope) -> Result<PendingPane>,
    ) -> Result<WindowPlan<PendingPane>> {
        Ok(WindowPlan {
            destination: self.destination,
            layout: self.layout.acquire(scope, None, acquire)?,
        })
    }

    fn reserve(
        &self,
        state: &Workspace,
        writer: &WriterState,
        scope: SessionScope,
        staged_windows: usize,
        claims: &mut Vec<LaunchClaim>,
    ) -> Result<()> {
        writer.check_new_window(state, self.destination.id, scope, staged_windows)?;
        self.layout
            .reserve(state, writer, scope, Some(self.destination.id), claims)
    }
}

impl LayoutPlan<PaneLaunch> {
    fn bind(boot: BootId, name: &str, layout: InitialLayout) -> Result<Self> {
        let mut panes = Vec::new();
        let tree = bind_layout(boot, name, layout, TiledLayout::MAX_LEVELS, &mut panes)?;
        let mut panes = panes.into_iter();
        Ok(Self {
            tree,
            first: panes.next().ok_or(Error::Invalid("empty window layout"))?,
            additional: panes.collect(),
        })
    }

    fn acquire(
        self,
        scope: SessionScope,
        cwd: Option<&Path>,
        acquire: &mut impl FnMut(PaneLaunch, SessionScope) -> Result<PendingPane>,
    ) -> Result<LayoutPlan<PendingPane>> {
        let mut start = |mut pane: PaneLaunch| {
            pane.inherit_directory(cwd);
            acquire(pane, scope)
        };
        Ok(LayoutPlan {
            tree: self.tree,
            first: start(self.first)?,
            additional: self
                .additional
                .into_iter()
                .map(start)
                .collect::<Result<_>>()?,
        })
    }

    fn reserve(
        &self,
        state: &Workspace,
        writer: &WriterState,
        scope: SessionScope,
        window: Option<WindowId>,
        claims: &mut Vec<LaunchClaim>,
    ) -> Result<()> {
        for (index, pane) in self.panes().enumerate() {
            claims.push(writer.claim_terminal(
                state,
                pane.binding(),
                scope,
                window.filter(|_| index == 0),
                claims.len(),
            )?);
        }
        Ok(())
    }

    fn directory_source(
        &self,
        state: &Workspace,
        scope: SessionScope,
        inherit_from: Option<ProcessRef>,
    ) -> Result<Option<Arc<TerminalProcess>>> {
        if self.panes().any(PaneLaunch::needs_directory) {
            state.directory_source(scope.id(), inherit_from)
        } else {
            Ok(None)
        }
    }
}

fn bind_layout(
    boot: BootId,
    name: &str,
    layout: InitialLayout,
    levels: usize,
    panes: &mut Vec<PaneLaunch>,
) -> Result<TiledLayout> {
    if levels == 0 {
        return Err(Error::Invalid("window layout depth"));
    }
    match layout {
        InitialLayout::Pane(InitialPane { cwd, argv, options }) => {
            if panes.len() == MAX_PANES_PER_WINDOW {
                return Err(Error::LayoutLimit);
            }
            let index = panes.len();
            let name = if index == 0 {
                name.to_owned()
            } else {
                format!("{name}-{}", index + 1)
            };
            let command = PaneCommand {
                cwd: cwd
                    .map(Directory::check)
                    .map(|cwd| cwd.checked)
                    .transpose()?,
                job: argv.map(|argv| (Job::Foreground, argv)),
                options,
                ..PaneCommand::default()
            };
            panes.push(command.bind(boot, name)?);
            let pane = u8::try_from(index)?;
            Ok(TiledLayout::Pane { pane })
        }
        InitialLayout::Split {
            axis,
            ratio,
            first,
            second,
        } => Ok(TiledLayout::join(
            axis,
            ratio,
            false,
            bind_layout(boot, name, *first, levels - 1, panes)?,
            bind_layout(boot, name, *second, levels - 1, panes)?,
        )),
    }
}

impl BuildDestination {
    fn install(
        &self,
        edit: &mut Edit,
        layout: &LayoutPlan<PendingPane>,
    ) -> Result<InitialWindowReceipt> {
        let mut entries = edit.state().directory.to_vec();
        let receipt = match self {
            Self::New(window) => window.install(layout, edit, &mut entries)?,
            Self::Split(destination) => {
                let index = destination.apply(
                    edit.state(),
                    &mut entries,
                    &layout.tree,
                    &layout.blocks(),
                )?;
                if let Some(pane) = layout.requested_focus() {
                    focus::select(&mut entries, index, pane.binding().process.block, false);
                }
                layout.register(edit, Some(destination.anchor().block))?;
                layout.receipt(entries[index].id)
            }
        };
        edit.replace_windows(entries);
        Ok(receipt)
    }
}

impl NewWindow {
    fn install(
        &self,
        layout: &LayoutPlan<PendingPane>,
        edit: &mut Edit,
        entries: &mut Vec<WindowView>,
    ) -> Result<InitialWindowReceipt> {
        let session = layout.first.scope().id();
        let state = edit.state();
        let automatic_name = self.name.is_none();
        let name = self.name.clone().unwrap_or_else(|| {
            next_tab_name(
                entries
                    .iter()
                    .chain(state.reserved_windows())
                    .filter(|entry| entry.session == session)
                    .map(|entry| entry.layout.name.as_str()),
            )
        });
        let focused = layout.requested_focus().unwrap_or(&layout.first);
        let activate = focused.focus() != LaunchFocus::Preserve
            || state.directory.active(entries, session).is_none();

        layout.register(edit, None)?;
        entries.push(WindowView {
            id: self.id,
            focus: WindowFocus::new(focused.binding().process.block),
            layout: WindowLayout {
                name,
                automatic_name,
                blocks: layout.blocks(),
                tree: layout.tree.clone(),
                floating: Vec::new(),
            },
            session,
        });
        if activate {
            focus::activate(entries, session, self.id);
        }

        Ok(layout.receipt(self.id))
    }
}

impl LayoutPlan<PendingPane> {
    fn blocks(&self) -> Vec<BlockId> {
        self.panes()
            .map(|pane| pane.binding().process.block)
            .collect()
    }

    fn requested_focus(&self) -> Option<&PendingPane> {
        self.panes()
            .rfind(|pane| pane.focus() == LaunchFocus::Request)
    }

    fn register(&self, edit: &mut Edit, mut after: Option<BlockId>) -> Result<()> {
        for pane in self.panes() {
            edit.register_pane(pane, after)?;
            if after.is_some() {
                after = Some(pane.binding().process.block);
            }
        }
        Ok(())
    }

    fn receipt(&self, window: WindowId) -> InitialWindowReceipt {
        InitialWindowReceipt {
            window,
            terminal: self.first.binding().clone(),
            additional_terminals: self
                .additional
                .iter()
                .map(|pane| pane.binding().clone())
                .collect(),
        }
    }

    fn publish(self) {
        self.first.publish();
        for pane in self.additional {
            pane.publish();
        }
    }
}
