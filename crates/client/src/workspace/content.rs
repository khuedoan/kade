use super::{Subscription, Workspace};
use crate::PaneId;
use crate::host::Host;
use crate::session::LiveTerminal;
use crate::session::demand::{Request, Retention, ViewTerminal};
use crate::session::structure::StructureRequest;
use crate::terminal::viewer::{InputSender, Message, ViewerPlan, channel};
use kade_protocol::ProcessRef;
use std::sync::Arc;

impl Workspace {
    /// Publish the visible tiles of this view in layout order.
    /// An empty viewport also releases the recent-tile allowance.
    #[must_use]
    pub fn show_viewers(
        &mut self,
        visible: impl IntoIterator<Item = PaneId, IntoIter: Clone>,
    ) -> bool {
        let changed = self.viewport.show(visible.into_iter());
        if changed && let Some(host) = self.workspace() {
            host.sessions.update_demand(&self.viewport);
        }
        changed
    }

    /// Tiles that can request content during a draw.
    #[must_use]
    pub fn visible_viewers(&self) -> &[PaneId] {
        self.viewport.visible()
    }

    /// Whether the current viewport keeps an existing screen.
    #[must_use]
    pub fn retains_viewer(&self, pane: PaneId) -> bool {
        self.viewport.retains(pane)
    }

    /// Release a screen when it has no viewer demand, pending first input, or Undo.
    #[must_use]
    pub fn release_viewer(&self, terminal: Retention<'_>) -> bool {
        let Some(host) = self.workspace() else {
            return false;
        };
        let Some(process) = terminal.process else {
            return false;
        };
        let Some(scope) = host.terminal_scope(process.block) else {
            return false;
        };
        host.sessions.release(scope, &self.viewport, terminal)
    }

    /// Find the viewed terminal in the live session and plan a watch.
    #[must_use]
    pub fn viewer_plan(&self, terminal: ViewTerminal<'_>, request: Request) -> Option<ViewerPlan> {
        let Subscription::Live(host) = &self.subscription else {
            return None;
        };
        let process = self.process(terminal.name)?;
        let watch = LiveTerminal::open(host, process)?.watch(terminal, request)?;
        Some(ViewerPlan::Watch(watch))
    }

    /// Recover a lost launch only at the exact placement that the session confirmed.
    #[must_use]
    pub fn recover_viewer(
        &self,
        request: &StructureRequest,
        name: &str,
        previous: Option<ProcessRef>,
    ) -> Option<ViewerPlan> {
        let Subscription::Live(host) = &self.subscription else {
            return None;
        };
        let process = self.process(name)?;
        let watch = LiveTerminal::open(host, process)?.recover_launch(previous, request)?;
        Some(ViewerPlan::Watch(watch))
    }

    /// Start a session attachment on a worker. Each view has its own input sender.
    /// Return none when the target is stale or the view already has a matching stream.
    #[must_use]
    pub fn attach(
        &self,
        host: &Host,
        id: PaneId,
        name: String,
        plan: ViewerPlan,
        send: impl Fn(Message) -> bool + Send + 'static,
    ) -> Option<InputSender> {
        let Subscription::Live(current) = &self.subscription else {
            return None;
        };
        let host = self.work_host(host).ok()?;
        let (mut input, driver) = channel(id);
        match &plan {
            ViewerPlan::Watch(watch) => {
                let process = watch.process();
                if self.process(&name) != Some(process) {
                    return None;
                }
                LiveTerminal::open(current, process)?.attach(&self.viewport, id, input.viewer())?;
            }
            ViewerPlan::Managed(pending) => {
                let binding = pending.binding;
                if pending.pane() != id
                    || binding.view != self.viewport.id
                    || binding.boot != current.catalog.version.epoch
                {
                    return None;
                }
                let window = binding.window;
                self.edits
                    .session(current, window, None)
                    .ok()?
                    .attach_launch(&self.viewport, id, window, input.viewer())?;
            }
        }
        input.order_with(Arc::clone(&self.run.as_ref()?.order));
        plan.start(host, name, &mut input, driver, send);
        Some(input)
    }
}
