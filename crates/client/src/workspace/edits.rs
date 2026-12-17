use super::{MoveTarget, Subscription, Workspace};
use crate::api::window_id;
use crate::host::{HostSnapshot, PendingLaunch};
use crate::session::structure::{
    Completion, EditReceipt, Focus, LaunchBinding, LaunchDirectory, LaunchTarget, PaneClose,
    Rejection, StructureEdit, StructureRequest, StructureTracker, Submission,
};
use crate::session::{LiveSession, SessionScope};
use crate::{Error, PaneId, Result};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::window::{LayoutEdit, MoveDestination, MoveSplit, WindowView};
use kade_protocol::{ProcessRef, WindowId};
use std::collections::{BTreeMap, HashSet};

/// A reserved write and the layout that this view can display before confirmation.
#[must_use]
pub struct AdmittedEdit {
    /// Work that can start now or must wait for an earlier reply.
    pub submission: Submission,
    /// The new layout when all of its members are already known.
    pub projected: Option<WindowView>,
}

/// A launch that has reserved its place in the view's input order.
#[must_use]
pub struct AdmittedLaunch {
    /// Start this viewer before dispatching the edit.
    pub worker: PendingLaunch,
    /// The ordered launch, possibly queued behind another placement.
    pub submission: Submission,
}

#[derive(Default)]
pub(super) struct ViewEdits {
    pub(super) opening: BTreeMap<WindowId, SessionScope>,
    pub(super) writes: StructureTracker,
}

pub(super) struct WindowEditor<'a> {
    session: LiveSession<'a>,
    window: WindowId,
    edits: &'a mut ViewEdits,
    exited: &'a HashSet<ProcessRef>,
}

impl Workspace {
    /// Reserve a pane and return its worker only after successful admission.
    ///
    /// # Errors
    /// Reject stale processes, an invalid destination or a full input queue.
    pub fn launch_pane(
        &mut self,
        window: WindowId,
        pane: PaneId,
        target: LaunchTarget<PaneId>,
    ) -> Result<AdmittedLaunch, Rejection> {
        let boot = self.live_epoch().ok_or(Rejection::Disconnected)?;
        match &target {
            LaunchTarget::Window {
                session,
                directory: LaunchDirectory::Inherit(process),
            } if !self.can_inherit(*process, *session) => {
                return Err(Rejection::TabChanged);
            }
            LaunchTarget::Split { anchor, .. } if *anchor == pane => {
                return Err(Rejection::TabChanged);
            }
            _ => {}
        }

        let binding = LaunchBinding {
            view: self.viewport.id,
            window,
            boot,
        };
        let (worker, admission) = PendingLaunch::new(pane, binding);
        let edit = StructureEdit::open(pane, target, admission);
        let submission = self
            .editor(window, edit.new_window_scope())?
            .submit(edit)?
            .submission;
        Ok(AdmittedLaunch { worker, submission })
    }

    fn can_inherit(&self, process: ProcessRef, scope: SessionScope) -> bool {
        let Subscription::Live(host) = &self.subscription else {
            return false;
        };
        if self.exited.contains(&process) {
            return false;
        }
        if let Some(block) = host.block(process.block) {
            return block.process == process
                && host
                    .owner(process.block)
                    .is_some_and(|(window, _)| window.session == scope.id());
        }
        self.edits
            .writes
            .confirms_launch(process, scope, &host.catalog.version)
    }

    /// Order a selection change with other writes. A queued selection of another
    /// window in the session can supersede the last confirmed selection.
    ///
    /// # Errors
    /// Reject stale block identities, invalid placement or a full queue.
    pub fn select(
        &mut self,
        window: WindowId,
        focus: Focus,
    ) -> Result<Option<Submission>, Rejection> {
        self.editor(window, None)?.select(focus)
    }

    /// Preview and order a change to the window's layout.
    ///
    /// # Errors
    /// Reject a stale layout, a disconnected workspace or a full queue.
    pub fn edit_layout(
        &mut self,
        window: WindowId,
        edit: LayoutEdit,
    ) -> Result<AdmittedEdit, Rejection> {
        self.editor(window, None)?
            .submit(StructureEdit::Layout(edit))
    }

    /// Close one selection of live panes with one Undo record.
    ///
    /// # Errors
    /// Reject empty, repeated or stale targets before reserving an input admission.
    pub fn close_panes(
        &mut self,
        window: WindowId,
        selection: Vec<PaneClose>,
    ) -> Result<Submission, Rejection> {
        let editor = self.editor(window, None)?;
        if selection.is_empty() {
            return Err(Rejection::TabChanged);
        }
        let mut selected = HashSet::new();
        for pane in &selection {
            editor.current_block(window, pane.process)?;
            if !selected.insert(pane.process.block) {
                return Err(Rejection::TabChanged);
            }
        }

        Ok(editor.submit(StructureEdit::Close(selection))?.submission)
    }

    pub(super) fn editor(
        &mut self,
        window: WindowId,
        create: Option<SessionScope>,
    ) -> Result<WindowEditor<'_>, Rejection> {
        let Subscription::Live(host) = &self.subscription else {
            return Err(Rejection::Disconnected);
        };
        let session = self.edits.session(host, window, create)?;
        Ok(WindowEditor {
            session,
            window,
            edits: &mut self.edits,
            exited: &self.exited,
        })
    }
}

impl WindowEditor<'_> {
    fn current_block(
        &self,
        window: WindowId,
        process: ProcessRef,
    ) -> Result<&WindowView, Rejection> {
        let session = self.session.snapshot().ok_or(Rejection::TabChanged)?;
        session
            .window(window)
            .filter(|tab| {
                tab.layout.blocks.contains(&process.block)
                    && session.process(process.block) == Some(process)
                    && !self.exited.contains(&process)
            })
            .ok_or(Rejection::TabChanged)
    }

    fn focus_unchanged(&self, focus: Focus) -> Result<bool, Rejection> {
        let (Focus::Block(process) | Focus::Zoom(process)) = focus else {
            return Ok(true);
        };
        let target = self.current_block(self.window, process)?;
        let zoom = matches!(focus, Focus::Zoom(_)).then_some(process.block);
        Ok(target.focus.focused_block_id == process.block && target.focus.zoomed_block_id == zoom)
    }

    fn select(self, focus: Focus) -> Result<Option<Submission>, Rejection> {
        let scope = self.session.scope();
        if self.focus_unchanged(focus)?
            && let Some(current) = self.session.snapshot()
            && current.active_window() == Some(self.window)
            && !self.edits.opening.values().any(|opening| *opening == scope)
            && !current
                .windows()
                .iter()
                .any(|tab| self.edits.writes.pending(tab.id))
        {
            return Ok(None);
        }
        Ok(Some(self.submit(StructureEdit::Focus(focus))?.submission))
    }

    fn submit(self, edit: StructureEdit) -> Result<AdmittedEdit, Rejection> {
        let catalog = &self.session.host().catalog;
        let tab = self.session.window(self.window);
        let preview = self.edits.writes.preview(tab, catalog, &edit)?;
        let projected = preview.as_deref().zip(tab).map(|(p, tab)| p.view(tab));
        let requested = edit.new_window_scope();
        let submission = self
            .edits
            .writes
            .submit(self.window, catalog.version, edit)?;

        if let Submission::Send(_) = &submission {
            self.edits.writes.set_preview(self.window, preview);
            if let Some(scope) = requested {
                self.edits.opening.insert(self.window, scope);
            }
        }
        Ok(AdmittedEdit {
            submission,
            projected,
        })
    }

    pub(super) fn move_destination(
        &self,
        pane: &TerminalBinding,
        target: MoveTarget,
    ) -> Result<MoveDestination, Rejection> {
        self.current_block(self.window, pane.process)?;
        if self
            .session
            .host()
            .named(&pane.name)
            .is_none_or(|block| block.process != pane.process)
        {
            return Err(Rejection::TabChanged);
        }
        let MoveTarget::Tab(split) = target else {
            return Ok(MoveDestination::NewWindow { id: window_id() });
        };
        let tab = self.session.window(split.id).ok_or(Rejection::TabChanged)?;
        let plan = split
            .plan(&tab.layout, pane.process.block)
            .ok_or(Rejection::TabChanged)?;
        let block = tab.layout.blocks[usize::from(plan.anchor.primary())];
        let anchor = split
            .anchor
            .or_else(|| self.session.snapshot()?.process(block).map(Into::into))
            .ok_or(Rejection::TabChanged)?;
        for process in anchor.members() {
            self.current_block(split.id, process)?;
        }
        Ok(MoveDestination::Split(MoveSplit {
            anchor: Some(anchor),
            ..split
        }))
    }
}

impl ViewEdits {
    pub(super) fn session<'host>(
        &self,
        host: &'host HostSnapshot,
        window: WindowId,
        create: Option<SessionScope>,
    ) -> Result<LiveSession<'host>, Rejection> {
        let tab = host.tab(window);
        let opening = self.opening.get(&window).copied();
        match (tab, opening, create) {
            (Some(tab), _, None) => LiveSession::listed(host, tab.session.into()),
            (None, Some(scope), None) | (None, None, Some(scope)) => {
                LiveSession::for_pending_window(host, scope)
            }
            _ => return Err(Rejection::TabChanged),
        }
        .ok_or(Rejection::Disconnected)
    }

    pub(super) fn settle(
        &mut self,
        host: &HostSnapshot,
        request: &StructureRequest,
        result: Result<Option<EditReceipt>>,
    ) -> Option<(Completion, Result<()>)> {
        let reply = self
            .writes
            .complete(request, result, &host.catalog.version)?;
        if let Completion::Send(ready) = &reply.0 {
            if let Some(tab) = host.tab(request.tab()) {
                self.writes
                    .advance_preview(tab, &host.catalog, ready.edit());
            } else if !self.opening.contains_key(&request.tab()) {
                self.writes.retire(request.tab());
                return Some((
                    Completion::Reconcile,
                    reply.1.and(Err(Error::Canceled("Window edit"))),
                ));
            }
        }
        if !self.writes.pending(request.tab()) {
            self.opening.remove(&request.tab());
        }
        Some(reply)
    }

    pub(super) fn observe(&mut self, host: &HostSnapshot) {
        self.writes.observe(&host.catalog.version, |id, targets| {
            (self.opening.contains_key(&id) || host.tab(id).is_some())
                && targets.iter().all(|target| {
                    host.named(&target.name)
                        .is_some_and(|block| block.process == target.process)
                })
        });
        self.opening
            .retain(|id, _| host.tab(*id).is_none() && self.writes.pending(*id));
    }
}
