use super::dispatch::ActionPolicy::{KeepPendingPaste, Workspace};
use super::dispatch::{Dispatch, Unavailable, ensure, require};
use crate::actions::{
    ClipboardAction, DirectoryAction, ForwardAction, OtherTabs, Page, ScrollAction, SessionAction,
    SessionMenuAction, TabAction,
};
use crate::blocks::preview::Target;
use crate::cycle::Cycle;
use crate::hosts::HostViewId;
use crate::tabs::close::CloseRequest;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::PaneId;
use kade_protocol::terminal::Claim;
use kade_protocol::{SessionId, WindowId};
use std::collections::BTreeSet;

impl Dispatch<'_, '_> {
    pub(super) fn other_session_action(
        self,
        host: HostViewId,
        target: SessionId,
        action: SessionMenuAction,
    ) -> Result<(), Unavailable> {
        self.try_apply(Workspace, |app, w, cx| {
            if action == SessionMenuAction::Close {
                return app.request_other_close(
                    host,
                    |owner| CloseRequest::session(&owner.workspace, target),
                    cx,
                );
            }
            let run = |owner: &mut Desktop, cx: &mut Context<Desktop>| {
                owner.workspace.catalog().session_name(target).is_some()
                    && owner.try_run(&action.command(target), w, cx)
            };
            let admitted = if matches!(
                action,
                SessionMenuAction::NewTab
                    | SessionMenuAction::Rename
                    | SessionMenuAction::ShowAll
                    | SessionMenuAction::ShowOnly
            ) {
                app.focus_in_host(host, w, cx, run)
            } else {
                app.machines
                    .host_view(host, cx)
                    .is_some_and(|owner| owner.update(cx, run))
            };
            if !admitted {
                app.feedback.show(
                    "This session action is no longer available. Check the selected machine.",
                    cx,
                );
            }
            admitted
        })
    }

    pub(super) fn other_tab_action(
        self,
        host: HostViewId,
        target: WindowId,
        action: TabAction,
    ) -> Result<(), Unavailable> {
        self.try_apply(Workspace, |app, w, cx| {
            let admitted = match action {
                TabAction::Close => {
                    return app.request_other_close(
                        host,
                        |owner| CloseRequest::tabs(&owner.workspace, &owner.settings, &[target]),
                        cx,
                    );
                }
                TabAction::Mark(mark) => app.machines.host_view(host, cx).is_some_and(|owner| {
                    owner.update(cx, |owner, cx| {
                        let Some(id) = owner.workspace.tab_to_mark(Some(target), mark) else {
                            return false;
                        };
                        owner.workspace.apply_tab_mark(&[id], mark);
                        cx.notify();
                        true
                    })
                }),
                TabAction::Rename | TabAction::MoveToSession => {
                    app.focus_in_host(host, w, cx, |owner, cx| {
                        owner.try_run(&action.command(target), w, cx)
                    })
                }
            };
            if !admitted {
                app.feedback.show(
                    "This tab action is no longer available. Check the selected machine.",
                    cx,
                );
            }
            admitted
        })
    }

    pub(super) fn adjacent_session_action(self, step: Cycle) -> Result<(), Unavailable> {
        let id = require(self.desktop().workspace.adjacent_session(step))?;
        self.apply(Workspace, |app, _, cx| app.browse_session(id, cx))
    }

    pub(super) fn move_tab_session_action(self, step: Cycle) -> Result<(), Unavailable> {
        let tab = require(self.desktop().workspace.movable_session_tab())?;
        let session = require(self.desktop().workspace.adjacent_session(step))?;
        self.apply(Workspace, |app, _, _| {
            let Desktop {
                feedback,
                workspace,
                ..
            } = app;
            workspace.assign_session(feedback, vec![tab], Some(session));
        })
    }

    pub(super) fn order_session_action(
        self,
        session: Option<SessionId>,
        step: isize,
    ) -> Result<(), Unavailable> {
        let order = require(self.desktop().workspace.session_order(session, step))?;
        self.apply(Workspace, |app, _, _| {
            let Desktop {
                feedback,
                workspace,
                ..
            } = app;
            workspace.order_session(feedback, order);
        })
    }

    pub(super) fn manage_sessions_action(self, mode: SessionAction) -> Result<(), Unavailable> {
        ensure(self.desktop().workspace.catalog().connected())?;
        self.show_page(Page::ManageSessions(mode))
    }

    pub(super) fn step_tab_action(self, step: isize) -> Result<(), Unavailable> {
        let app = self.desktop();
        let target = require(app.workspace.listed_target(|index| {
            Some(index.map_or(0, |index| index.saturating_add_signed(step)))
        }))?;
        self.select_tab_action(target)
    }

    pub(super) fn close_sibling_tabs_action(self, side: OtherTabs) -> Result<(), Unavailable> {
        if !self.desktop().workspace.active_tab_in_scope() {
            return Err(Unavailable);
        }
        let tabs: Vec<_> = self.desktop().workspace.sibling_tabs(side).collect();
        self.close_tabs_action(&tabs)
    }

    pub(super) fn close_session_action(self, id: SessionId) -> Result<(), Unavailable> {
        let close = require(CloseRequest::session(&self.desktop().workspace, id))?;
        self.try_apply(Workspace, |app, _, cx| app.request_close(close, cx))
    }

    pub(super) fn close_focused_pane_action(self) -> Result<(), Unavailable> {
        let workspace = &self.desktop().workspace;
        if !workspace.active_tab_in_scope() {
            return Err(Unavailable);
        }
        match require(workspace.pane_target())? {
            Target::Terminal(id) => {
                ensure(workspace.can_close_pane())?;
                self.close_panes_action(&[id].into())
            }
            Target::File(id) => self.apply(Workspace, |app, _, cx| app.close_file_pane(id, cx)),
        }
    }

    pub(super) fn close_other_panes_action(self) -> Result<(), Unavailable> {
        let workspace = &self.desktop().workspace;
        let layout = workspace.layout();
        ensure(workspace.active_tab_in_scope() && layout.has_splits())?;
        let mut others = layout.pane_ids();
        others.remove(&require(layout.focused())?);
        if others.iter().all(|id| workspace.file_block(*id).is_some()) {
            return self.apply(Workspace, |app, _, cx| {
                for id in others {
                    app.close_file_pane(id, cx);
                }
            });
        }
        ensure(workspace.can_close_tab(workspace.tabs().current().id))?;
        self.close_panes_action(&others)
    }

    pub(super) fn close_panes_action(self, panes: &BTreeSet<PaneId>) -> Result<(), Unavailable> {
        let close = require(CloseRequest::panes(&self.desktop().workspace, panes))?;
        self.try_apply(Workspace, |app, _, cx| app.request_close(close, cx))
    }

    pub(super) fn claim_pane_action(self, claim: Claim) -> Result<(), Unavailable> {
        let id = require(self.desktop().workspace.focused_pane())?;
        ensure(self.desktop().workspace.panes()[&id].can_claim(claim))?;
        self.apply(Workspace, |Desktop { workspace, .. }, _, _| {
            workspace.claim_pane(id, claim);
        })
    }

    pub(super) fn clipboard_action(self, clipboard: ClipboardAction) -> Result<(), Unavailable> {
        let pane = require(self.desktop().workspace.focused_pane())?;
        self.apply(KeepPendingPaste, |app, _, cx| {
            app.terminal_clipboard(Some(pane), clipboard, cx);
        })
    }

    pub(super) fn scroll_action(self, scroll: ScrollAction) -> Result<(), Unavailable> {
        let pane = require(self.desktop().workspace.focused_pane())?;
        self.apply(Workspace, |app, _, cx| {
            let Desktop {
                feedback,
                grid,
                workspace,
                ..
            } = app;
            workspace.scroll_terminal(pane, &grid.pane_clock, feedback, scroll, cx);
        })
    }

    pub(super) fn browse_directory(
        self,
        kind: DirectoryAction,
        path: &str,
    ) -> Result<(), Unavailable> {
        ensure(self.desktop().workspace.can_browse_directory(kind))?;
        self.apply(Workspace, |app, _, cx| {
            let Desktop {
                input,
                overlay,
                workspace,
                ..
            } = app;
            overlay.browse_directory(workspace, input, kind, path.to_owned(), cx);
        })
    }

    pub(super) fn forward_port(self, kind: &ForwardAction) -> Result<(), Unavailable> {
        ensure(self.desktop().workspace.host().is_remote())?;
        self.apply(Workspace, |app, _, cx| {
            let Desktop {
                input,
                overlay,
                workspace,
                ..
            } = app;
            overlay.forward_action(workspace, input, kind.clone(), cx);
        })
    }

    pub(super) fn step_host_action(self, step: Cycle) -> Result<(), Unavailable> {
        self.apply(Workspace, |app, w, cx| {
            let Desktop {
                input,
                machines,
                workspace,
                ..
            } = app;
            machines.step_host(workspace, input, step, w, cx);
        })
    }
}

impl WorkspaceView {
    fn can_browse_directory(&self, kind: DirectoryAction) -> bool {
        self.view().native_io()
            && match kind {
                DirectoryAction::OpenTab => self.can_add_tab() && self.catalog().connected(),
                DirectoryAction::Insert(pane) => self.focused_pane() == Some(pane),
                DirectoryAction::Copy => true,
            }
    }
}
