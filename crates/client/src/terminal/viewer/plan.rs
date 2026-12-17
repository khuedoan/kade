//! Order a terminal launch or a watch with other changes to its workspace.

use super::{Driver, Event, InputSender, Viewer};
#[cfg(feature = "simulation")]
use crate::PaneId;
use crate::block::Priority;
use crate::host::{Host, PendingLaunch};
use crate::session::structure::Reply;
use crate::workspace::work;
use kade_protocol::ProcessRef;
use kade_protocol::terminal::Address;
use std::thread;

/// An attachment bound to one confirmed terminal process.
pub struct Watch {
    process: ProcessRef,
    priority: Priority,
    interrupted: bool,
}

impl Watch {
    pub(crate) const fn new(process: ProcessRef, priority: Priority, interrupted: bool) -> Self {
        Self {
            process,
            priority,
            interrupted,
        }
    }

    pub(crate) const fn process(&self) -> ProcessRef {
        self.process
    }
}

/// How a viewer obtains its first stream.
pub enum ViewerPlan {
    /// Follow a terminal chosen by this view's demand.
    Watch(Watch),
    /// Wait for admission, launch once and use the stream from the receipt.
    Managed(PendingLaunch),
}

impl ViewerPlan {
    /// Bind a simulated viewer to an existing catalog block.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub const fn observed(process: ProcessRef) -> Self {
        Self::Watch(Watch::new(process, Priority::Resume, false))
    }

    /// A known process can stay dormant until it becomes visible.
    #[must_use]
    pub const fn process(&self) -> Option<ProcessRef> {
        match self {
            Self::Watch(watch) => Some(watch.process),
            Self::Managed(_) => None,
        }
    }

    fn prepare(&self, input: &mut InputSender) {
        if matches!(self, Self::Watch(watch) if watch.interrupted) {
            input.interrupt();
        }
    }

    /// Bind a simulated viewer to the same process and input boundary as a live one.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub fn simulate(&self, id: PaneId, fallback: ProcessRef) -> (InputSender, Driver) {
        let (mut input, driver) = super::simulated(id, self.process().unwrap_or(fallback));
        self.prepare(&mut input);
        (input, driver)
    }
}

/// Worker reports in delivery order. Placement is always reported before the first frame.
pub enum Message {
    /// Return a launch receipt or rejection to the originating session.
    Mutation(work::Reply),
    /// A terminal change tied to the lifetime of the viewer.
    Pane(Viewer, Event),
}

impl ViewerPlan {
    pub(crate) fn start(
        self,
        host: Host,
        name: String,
        input: &mut InputSender,
        driver: Driver,
        send: impl Fn(Message) -> bool + Send + 'static,
    ) {
        self.prepare(input);
        let viewer = input.viewer();
        thread::spawn(move || {
            let emit = |event| send(Message::Pane(viewer.clone(), event));
            match self {
                Self::Managed(pending) => {
                    let binding = pending.binding;
                    let mut listening = true;
                    let mut attempted = None;
                    let Some((host, registration)) = pending.register(
                        &name,
                        || viewer.active_pane().is_some(),
                        |reply| {
                            match &reply {
                                Reply::Registered { terminal, .. } => {
                                    viewer.bind_launch(terminal.process);
                                }
                                Reply::Edited(request, Err(_)) => attempted = Some(request.clone()),
                                _ => {}
                            }
                            listening =
                                send(Message::Mutation(work::Reply::placed(binding.view, reply)));
                            listening
                        },
                    ) else {
                        if listening && viewer.active_pane().is_some() {
                            emit(Event::LaunchFailed(attempted));
                        }
                        return;
                    };
                    driver.registered(&host, &name, registration, emit);
                }
                Self::Watch(watch) => {
                    driver.connect(
                        &host,
                        &name,
                        Address::Bound(watch.process),
                        watch.priority,
                        emit,
                    );
                }
            }
        });
    }
}
