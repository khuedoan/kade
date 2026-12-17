use super::{LiveSession, SessionEngines, SessionIndex};
use crate::block::Priority;
use crate::host::HostSnapshot;
use crate::session::SessionScope;
use crate::session::demand::{RECENT_PANES, Request, Retention, ViewTerminal};
use crate::session::structure::StructureRequest;
use crate::terminal::ScreenStatus;
use crate::terminal::viewer::{InputSender, Viewer, Watch};
use crate::{PaneId, terminal};
use kade_protocol::{BootId, ProcessRef, WindowId};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ViewId(u64);

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Slot {
    view: ViewId,
    pane: PaneId,
}

pub(crate) struct Viewport {
    pub(crate) id: ViewId,
    visible: Vec<PaneId>,
    recent: Vec<PaneId>,
}

impl Default for Viewport {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: ViewId(NEXT.fetch_add(1, Ordering::Relaxed)),
            visible: Vec::new(),
            recent: Vec::new(),
        }
    }
}

impl Viewport {
    pub(crate) fn show(&mut self, visible: impl Iterator<Item = PaneId> + Clone) -> bool {
        if self.visible.iter().copied().eq(visible.clone()) {
            return false;
        }
        let visible = visible.collect::<Vec<_>>();
        if visible.is_empty() {
            self.recent.clear();
        } else {
            self.recent.retain(|id| !visible.contains(id));
            self.recent.extend(
                self.visible
                    .iter()
                    .copied()
                    .filter(|id| !visible.contains(id)),
            );
            let expired = self.recent.len().saturating_sub(RECENT_PANES);
            self.recent.drain(..expired);
        }
        self.visible = visible;
        true
    }

    pub(crate) fn retains(&self, pane: PaneId) -> bool {
        self.interest(pane) != Interest::Cold
    }

    pub(crate) fn visible(&self) -> &[PaneId] {
        &self.visible
    }

    fn interest(&self, pane: PaneId) -> Interest {
        if self.visible.contains(&pane) {
            Interest::Visible
        } else if self.recent.contains(&pane) {
            Interest::Recent
        } else {
            Interest::Cold
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interest {
    Visible,
    Recent,
    Cold,
}

#[derive(Clone, Copy)]
enum Target {
    Terminal(ProcessRef),
    Launch {
        window: WindowId,
        boot: BootId,
        session: SessionScope,
    },
}

#[derive(Clone)]
struct Attachment {
    target: Target,
    viewer: Viewer,
    interest: Interest,
}

impl Attachment {
    fn process(&self) -> Option<ProcessRef> {
        match self.target {
            Target::Terminal(process) => Some(process),
            Target::Launch { .. } => self.viewer.process(),
        }
    }

    fn obsolete(&self, host: &HostSnapshot) -> bool {
        if let Some(process) = self.process() {
            return process.boot != host.catalog.version.epoch
                || host
                    .block(process.block)
                    .is_some_and(|next| next.process != process);
        }
        matches!(self.target, Target::Launch { boot, .. } if boot != host.catalog.version.epoch)
    }

    fn scope(&self, host: &HostSnapshot, owner: Option<SessionScope>) -> Option<SessionScope> {
        if let Some(process) = self.process() {
            return host.terminal_scope(process.block);
        }
        let Target::Launch {
            window, session, ..
        } = self.target
        else {
            return None;
        };
        host.tab(window)
            .map(|tab| SessionScope::from(tab.session))
            .or(owner)
            .or_else(|| host.sessions.get(session).map(|_| session))
    }
}

#[derive(Default)]
pub(super) struct Viewers {
    attachments: HashMap<Slot, Attachment>,
}

impl SessionEngines {
    pub(super) fn relocate_viewers(&self, host: &HostSnapshot) {
        let mut moved = Vec::new();
        {
            let mut pending = self.pending.lock().expect("pending sessions");
            pending.catalog = Arc::downgrade(&host.snapshot);
            pending.viewers.reconcile(host, None, &mut moved);
        }
        for (&scope, handle) in &self.entries {
            handle
                .lock()
                .viewers
                .reconcile(host, Some(scope), &mut moved);
        }
        for (scope, slot, attachment) in moved {
            self.entries[&scope]
                .lock()
                .viewers
                .attachments
                .insert(slot, attachment);
        }
    }
}

impl Viewers {
    pub(super) fn is_empty(&self) -> bool {
        self.attachments.is_empty()
    }

    fn reconcile(
        &mut self,
        host: &HostSnapshot,
        owner: Option<SessionScope>,
        moved: &mut Vec<(SessionScope, Slot, Attachment)>,
    ) {
        self.attachments.retain(|slot, attachment| {
            if attachment.viewer.active_pane().is_none() {
                return false;
            }
            if attachment.obsolete(host) {
                attachment.viewer.retire();
                return false;
            }
            if let Some(next) = attachment.scope(host, owner)
                && owner != Some(next)
            {
                moved.push((next, *slot, attachment.clone()));
                return false;
            }
            true
        });
    }
}

impl SessionIndex {
    pub(crate) fn update_demand(&self, view: &Viewport) {
        self.for_each_viewer_set(|viewers| viewers.update_demand(view));
    }

    pub(crate) fn release(
        &self,
        scope: SessionScope,
        view: &Viewport,
        terminal: Retention<'_>,
    ) -> bool {
        self.engine(scope)
            .is_some_and(|mut engine| engine.viewers.release(view, terminal))
    }
}

impl Viewers {
    fn update_demand(&mut self, view: &Viewport) {
        self.attachments.retain(|slot, attachment| {
            if slot.view == view.id {
                attachment.interest = view.interest(slot.pane);
            }
            attachment.viewer.active_pane().is_some()
        });
    }

    pub(super) fn retire(&mut self) {
        for (_, attachment) in self.attachments.drain() {
            attachment.viewer.retire();
        }
    }

    fn release(&mut self, view: &Viewport, terminal: Retention<'_>) -> bool {
        let key = Slot {
            view: view.id,
            pane: terminal.pane,
        };
        let attachment = self.attachments.get(&key);
        let interest = attachment.map_or_else(
            || view.interest(terminal.pane),
            |attachment| attachment.interest,
        );
        if attachment.is_some_and(|attachment| {
            attachment.viewer.active_pane().is_some()
                && terminal
                    .input
                    .is_none_or(|input| !attachment.viewer.matches(&input.viewer()))
        }) {
            return false;
        }
        let can_release = terminal.process.is_some()
            && !terminal.restoring
            && interest == Interest::Cold
            && !matches!(
                terminal.status,
                ScreenStatus::Dormant | ScreenStatus::Closed(_)
            )
            && (terminal.status.has_screen()
                || !terminal.input.is_some_and(InputSender::pending_input));
        if can_release && let Some(attachment) = self.attachments.remove(&key) {
            attachment.viewer.retire();
        }
        can_release
    }
}

pub(crate) struct LiveTerminal<'host> {
    session: LiveSession<'host>,
    process: ProcessRef,
}

impl<'host> LiveTerminal<'host> {
    pub(crate) fn open(host: &'host HostSnapshot, process: ProcessRef) -> Option<Self> {
        let scope = host.terminal_scope(process.block)?;
        let session = LiveSession::listed(host, scope)?;
        (session.snapshot()?.process(process.block) == Some(process))
            .then_some(Self { session, process })
    }

    pub(crate) fn watch(self, terminal: ViewTerminal<'_>, request: Request) -> Option<Watch> {
        let restarted = if let Some(previous) = terminal.process {
            terminal::recovery(previous, Some(self.process))?;
            previous.boot != self.process.boot
        } else {
            false
        };
        let priority = match (terminal.status, request) {
            (ScreenStatus::Dormant, Request::Focus)
            | (ScreenStatus::Disconnected, Request::Retry) => Priority::User,
            (ScreenStatus::Dormant, Request::Show)
            | (ScreenStatus::Disconnected | ScreenStatus::Closed(_), Request::Resume) => {
                Priority::Resume
            }
            (ScreenStatus::Disconnected, Request::Focus) if restarted => Priority::User,
            (ScreenStatus::Disconnected, Request::Show | Request::Disconnected) if restarted => {
                Priority::Resume
            }
            _ => return None,
        };
        Some(Watch::new(
            self.process,
            priority,
            restarted || terminal.status.is_closed(),
        ))
    }

    pub(crate) fn recover_launch(
        self,
        previous: Option<ProcessRef>,
        request: &StructureRequest,
    ) -> Option<Watch> {
        let window = self.session.window(request.tab())?;
        if request.epoch() != self.process.boot
            || !window.layout.blocks.contains(&self.process.block)
            || previous.is_some_and(|known| known != self.process)
        {
            return None;
        }
        Some(Watch::new(self.process, Priority::Resume, true))
    }

    pub(crate) fn attach(self, view: &Viewport, pane: PaneId, viewer: Viewer) -> Option<()> {
        self.session
            .attach(view, pane, Target::Terminal(self.process), viewer)
    }
}

impl LiveSession<'_> {
    pub(crate) fn attach_launch(
        self,
        view: &Viewport,
        pane: PaneId,
        window: WindowId,
        viewer: Viewer,
    ) -> Option<()> {
        let boot = self.host().catalog.version.epoch;
        let session = self.scope();
        self.attach(
            view,
            pane,
            Target::Launch {
                window,
                boot,
                session,
            },
            viewer,
        )
    }

    fn attach(
        mut self,
        view: &Viewport,
        pane: PaneId,
        target: Target,
        viewer: Viewer,
    ) -> Option<()> {
        let slot = Slot {
            view: view.id,
            pane,
        };
        let attachments = &mut self.viewers().attachments;
        attachments.retain(|_, attachment| attachment.viewer.active_pane().is_some());
        if attachments.contains_key(&slot)
            || matches!(target, Target::Terminal(process) if attachments.iter()
                .any(|(key, attachment)| key.view == slot.view && attachment.process() == Some(process)))
        {
            return None;
        }
        attachments.insert(
            slot,
            Attachment {
                target,
                viewer,
                interest: view.interest(pane),
            },
        );
        Some(())
    }
}
