use crate::settings::Settings;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use anyhow::{Result, bail, ensure};
use gpui::Context;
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
        files: Vec<PaneId>,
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
        let (files, terminals): (Vec<_>, Vec<_>) = ids
            .iter()
            .copied()
            .partition(|&id| view.file_block(id).is_some());
        let panes: Vec<_> = terminals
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
            [pane] if files.is_empty() => pane.title.clone(),
            _ => format!("{} panes", ids.len()),
        };

        Self::new(
            view,
            Target::Panes {
                tab,
                session: window.session,
                panes,
                files,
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
            Target::Panes { panes, files, .. } if panes.len() == 1 && files.is_empty() => {
                "Close pane?"
            }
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

impl Desktop {
    pub(super) fn apply_close(
        &mut self,
        close: CloseRequest,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(close.same_run(&self.workspace), CHANGED);

        match close.target {
            Target::Tabs { active, tabs } => {
                let indices: Vec<_> = tabs
                    .iter()
                    .filter_map(|tab| self.workspace.tabs().position(tab.id()))
                    .collect();
                let catalog = self.workspace.catalog();
                let request = match catalog.close_tabs(active, tabs, close.name) {
                    Err(Rejection::TabChanged) => bail!(CHANGED),
                    result => result?,
                };
                let work = catalog.close_work(self.workspace.host(), request)?;

                self.workspace
                    .hold_tab_close_input(&mut self.input, &indices);
                self.workspace.start(work);
            }
            Target::Panes {
                tab,
                session,
                panes,
                files,
            } => {
                ensure!(
                    files.is_empty()
                        || (self.workspace.tabs().current().id == tab
                            && files.iter().all(|&id| self.workspace.layout().contains(id)
                                && self.workspace.file_block(id).is_some())),
                    CHANGED
                );
                ensure!(
                    self.workspace.catalog().tab(tab).is_some_and(|window| {
                        window.session == session
                            && panes
                                .iter()
                                .all(|pane| contains(&self.workspace, window, pane.process))
                    }),
                    CHANGED
                );
                let mut layout = self.workspace.layout().clone();
                let closing = |id: PaneId| {
                    let process = self
                        .workspace
                        .panes()
                        .get(&id)
                        .and_then(|pane| pane.process);
                    panes.iter().any(|pane| Some(pane.process) == process)
                };
                let hold_input = self.workspace.tabs().current().id == tab
                    && layout.focused().is_some_and(closing);
                if hold_input {
                    layout.retain(|id| !closing(id) && !files.contains(&id));
                }

                self.submit_pane_close(tab, panes)?;
                for id in files {
                    self.close_file_pane(id, cx);
                }
                if hold_input && layout.is_empty() {
                    let active = self.workspace.tabs().active();
                    self.workspace
                        .hold_tab_close_input(&mut self.input, &[active]);
                } else if hold_input {
                    self.workspace
                        .hold_close_input(&mut self.input, layout.focused());
                }
            }
            Target::Session {
                id,
                focus,
                contents,
            } => {
                let catalog = self.workspace.catalog();
                ensure!(
                    SessionContents::read(&self.workspace, id).as_ref() == Some(&contents)
                        && contents.windows.iter().all(|&id| {
                            catalog.tab(id).zip(catalog.visible_tab(id)).is_some_and(
                                |(tab, projected)| tab.layout.blocks == projected.layout.blocks,
                            )
                        }),
                    CHANGED
                );
                let request = catalog.close_session(id, focus)?;
                let work = catalog.close_work(self.workspace.host(), request)?;
                self.workspace.start(work);
            }
        }

        Ok(())
    }
}
