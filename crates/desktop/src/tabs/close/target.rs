use crate::settings::Settings;
use crate::workspace::WorkspaceView;
use kade_client::PaneId;
use kade_client::session::structure::{PaneClose, Rejection};
use kade_client::workspace::close::TabClose;
use kade_protocol::api::window::WindowView;
use kade_protocol::{BlockId, BootId, ProcessRef, SessionId, WindowId};
use std::collections::BTreeSet;

const CHANGED: &str = "The host or selection changed. Review the selection again.";

pub(crate) struct CloseRequest {
    host: String,
    run: BootId,
    target: Target,
    pub(super) name: String,
}

enum Target {
    Tabs {
        active: WindowId,
        tabs: Vec<TabClose>,
    },
    Panes {
        tab: WindowId,
        session: Option<SessionId>,
        panes: Vec<PaneClose>,
    },
    Session {
        id: SessionId,
        focus: Option<BlockId>,
        contents: SessionContents,
    },
}

#[derive(PartialEq, Eq)]
struct SessionContents {
    windows: BTreeSet<WindowId>,
    terminals: Vec<(ProcessRef, Option<WindowId>)>,
    services: BTreeSet<BlockId>,
}

impl CloseRequest {
    fn new(view: &WorkspaceView, target: Target, name: String) -> Option<Self> {
        Some(Self {
            host: view.host().identity().to_owned(),
            run: view.catalog().live_epoch()?,
            target,
            name,
        })
    }

    pub(crate) fn tabs(
        view: &WorkspaceView,
        settings: &Settings,
        ids: &[WindowId],
    ) -> Option<Self> {
        let name = match ids {
            [] => return None,
            [id] => view.tab_action_label(settings, *id)?.to_owned(),
            _ => format!("{} tabs", ids.len()),
        };
        let tabs = ids
            .iter()
            .map(|&id| {
                let focus = view
                    .tabs()
                    .position(id)
                    .and_then(|index| view.tabs()[index].layout.focused())
                    .and_then(|pane| view.panes().get(&pane)?.process);
                view.catalog().review_tab(id, focus).ok()
            })
            .collect::<Option<_>>()?;
        Self::new(
            view,
            Target::Tabs {
                active: view.tabs().current().id,
                tabs,
            },
            name,
        )
    }

    pub(crate) fn panes(view: &WorkspaceView, ids: &BTreeSet<PaneId>) -> Option<Self> {
        let tab = view.tabs().current().id;
        let window = view.catalog().tab(tab)?;
        let panes: Vec<_> = ids
            .iter()
            .map(|id| {
                let pane = view.panes().get(id)?;
                let process = pane.process?;
                contains(view, window, process).then(|| PaneClose {
                    process,
                    title: view.pane_label(pane).to_owned(),
                })
            })
            .collect::<Option<_>>()?;
        let name = match panes.as_slice() {
            [] => return None,
            [pane] => pane.title.clone(),
            _ => format!("{} panes", panes.len()),
        };

        Self::new(
            view,
            Target::Panes {
                tab,
                session: window.session,
                panes,
            },
            name,
        )
    }

    pub(crate) fn session(view: &WorkspaceView, id: SessionId) -> Option<Self> {
        let contents = SessionContents::read(view, id)?;
        let focus = view
            .focused_pane()
            .and_then(|pane| view.panes().get(&pane)?.process)
            .filter(|process| contents.terminals.iter().any(|(p, _)| *p == *process))
            .map(|process| process.block);
        let name = view.catalog().session_name(id)?.to_owned();

        Self::new(
            view,
            Target::Session {
                id,
                focus,
                contents,
            },
            name,
        )
    }

    pub(super) const fn title(&self) -> &'static str {
        match &self.target {
            Target::Tabs { tabs, .. } if tabs.len() == 1 => "Close tab?",
            Target::Tabs { .. } => "Close selected tabs?",
            Target::Panes { panes, .. } if panes.len() == 1 => "Close pane?",
            Target::Panes { .. } => "Close selected panes?",
            Target::Session { .. } => "Close session?",
        }
    }

    pub(super) fn each_process(&self, mut visit: impl FnMut(ProcessRef)) {
        match &self.target {
            Target::Tabs { tabs, .. } => tabs
                .iter()
                .flat_map(|tab| tab.terminals().iter().copied())
                .for_each(visit),
            Target::Panes { panes, .. } => panes.iter().for_each(|pane| visit(pane.process)),
            Target::Session { contents, .. } => contents
                .terminals
                .iter()
                .for_each(|(process, _)| visit(*process)),
        }
    }

    pub(super) fn same_run(&self, view: &WorkspaceView) -> bool {
        self.host == view.host().identity() && view.catalog().live_epoch() == Some(self.run)
    }
}

impl SessionContents {
    fn read(view: &WorkspaceView, id: SessionId) -> Option<Self> {
        let catalog = view.catalog();
        let live = catalog.live()?;
        catalog.session_name(id)?;
        let windows = catalog
            .tabs()
            .iter()
            .filter(|tab| tab.session == Some(id))
            .map(|tab| tab.id)
            .collect();
        let terminals = live
            .terminals
            .iter()
            .filter(|pane| pane.session == Some(id))
            .map(|pane| {
                let process = catalog.live_block(pane.block_id)?.process;
                Some((process, catalog.owner(process.block).map(|tab| tab.id)))
            })
            .collect::<Option<_>>()?;
        let services = live
            .services
            .iter()
            .filter(|service| service.session == Some(id))
            .map(|service| service.block_id)
            .collect();

        Some(Self {
            windows,
            terminals,
            services,
        })
    }
}

fn contains(view: &WorkspaceView, window: &WindowView, process: ProcessRef) -> bool {
    window.layout.blocks.contains(&process.block) && view.catalog().process_name(process).is_some()
}
