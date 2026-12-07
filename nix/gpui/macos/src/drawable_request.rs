//! Keep at most one drawable ahead of each window. `nextDrawable` can block
//! for a second and has no nonblocking variant or configurable timeout.
// Backport of GPUI #728. The 0.3 scheduler exposes a dedicated executor
// without the thread builder. Set the QoS on that worker once.
use crate::renderer::MetalRenderer;
use gpui::{BackgroundExecutor, DedicatedExecutor};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use std::{cell::OnceCell, sync::Arc, time::Duration};

type Drawable = Retained<ProtocolObject<dyn CAMetalDrawable>>;
const COLD_BUDGET: Duration = Duration::from_millis(2);

pub(crate) enum Acquired {
    Drawable(Drawable),
    Synchronous,
    Pending,
    Failed,
}

/// Encapsulates all mailbox state transitions so no caller outside this module
/// can remove an in-flight request while an [`Acquisition`] guard holds it.
mod mailbox {
    use super::{Acquired, Drawable};
    use objc2::{Message, rc::Retained};
    use objc2_foundation::NSSize;
    use objc2_metal::MTLTexture;
    use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
    use parking_lot::{Condvar, Mutex};
    use std::{sync::Arc, time::Duration};

    struct Layer(Retained<CAMetalLayer>);
    struct AcquiredDrawable(Drawable);

    // SAFETY: Only nextDrawable runs on the render thread, never AppKit or layer
    // configuration. The layer is retained through that call, including if the
    // window closes. This relies on Core Animation synchronizing acquisition with
    // changes to drawableSize, contentsScale, opaque and presentsWithTransaction,
    // and allowing release of the retained Metal layer on the worker.
    unsafe impl Send for Layer {}
    // SAFETY: Metal allows cross-thread drawable handoff. The worker relinquishes
    // the retained drawable under the mutex before the window uses it.
    unsafe impl Send for AcquiredDrawable {}

    #[derive(Default)]
    enum State {
        #[default]
        Idle,
        Queued {
            size: NSSize,
            layer: Layer,
        },
        Acquiring {
            size: NSSize,
            discard: bool,
        },
        // The request belongs to a detached display. Its Metal call still
        // owns the slot, but even a matching texture is no longer usable.
        Retiring,
        Complete {
            size: NSSize,
            drawable: Option<AcquiredDrawable>,
        },
    }

    impl State {
        fn requested_size(&self) -> Option<NSSize> {
            match self {
                Self::Idle | Self::Retiring => None,
                Self::Queued { size, .. }
                | Self::Acquiring { size, .. }
                | Self::Complete { size, .. } => Some(*size),
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Mailbox {
        state: Mutex<State>,
        completed: Condvar,
    }

    /// Only this guard completes the Metal call. An early return or Rust
    /// unwind publishes failure and wakes any waiting transaction.
    pub(super) struct Acquisition {
        mailbox: Arc<Mailbox>,
        layer: Layer,
        result: Option<AcquiredDrawable>,
    }

    impl Acquisition {
        pub(super) fn run(mut self) {
            #[cfg(feature = "presentation-trace")]
            let drawable = crate::presentation::acquire(&self.layer.0, true);
            #[cfg(not(feature = "presentation-trace"))]
            let drawable = self.layer.0.nextDrawable();
            self.result = drawable.map(AcquiredDrawable);
        }

        #[cfg(test)]
        pub(super) fn is_discarded(&self) -> bool {
            matches!(
                *self.mailbox.state.lock(),
                State::Acquiring { discard: true, .. }
            )
        }
    }

    impl Drop for Acquisition {
        fn drop(&mut self) {
            let unwanted = self.mailbox.finish(self.result.take());
            drop(unwanted);
        }
    }

    impl Mailbox {
        pub(super) fn queue_if_idle(&self, layer: &CAMetalLayer, spawn_worker: impl FnOnce()) {
            let mut state = self.state.lock();
            if matches!(*state, State::Idle) {
                *state = State::Queued {
                    size: layer.drawableSize(),
                    layer: Layer(layer.retain()),
                };
                spawn_worker();
            }
        }

        pub(super) fn begin(self: &Arc<Self>) -> Option<Acquisition> {
            let mut state = self.state.lock();
            // A transaction can cancel queued work before the worker runs.
            match std::mem::replace(&mut *state, State::Idle) {
                State::Queued { size, layer } => {
                    *state = State::Acquiring {
                        size,
                        discard: false,
                    };
                    Some(Acquisition {
                        mailbox: self.clone(),
                        layer,
                        result: None,
                    })
                }
                other => {
                    *state = other;
                    None
                }
            }
        }

        fn finish(&self, result: Option<AcquiredDrawable>) -> Option<AcquiredDrawable> {
            let mut state = self.state.lock();
            let unwanted = match std::mem::replace(&mut *state, State::Idle) {
                State::Retiring | State::Acquiring { discard: true, .. } => result,
                State::Acquiring {
                    size,
                    discard: false,
                } => {
                    *state = State::Complete {
                        size,
                        drawable: result,
                    };
                    None
                }
                other => {
                    *state = other;
                    unreachable!("Acquisition owns the only in-flight request")
                }
            };
            drop(state);
            self.completed.notify_one();
            unwanted
        }

        pub(super) fn discard(&self) {
            let mut state = self.state.lock();
            match &mut *state {
                State::Acquiring { discard, .. } => *discard = true,
                State::Retiring => {}
                _ => {
                    let unused = std::mem::take(&mut *state);
                    drop(state);
                    drop(unused);
                }
            }
        }

        pub(super) fn retire(&self) {
            let mut state = self.state.lock();
            let replacement = match *state {
                State::Acquiring { .. } | State::Retiring => State::Retiring,
                _ => State::Idle,
            };
            let unused = std::mem::replace(&mut *state, replacement);
            drop(state);
            drop(unused);
        }

        pub(super) fn take_for_draw(
            &self,
            layer: &CAMetalLayer,
            presents_with_transaction: bool,
            cold_budget: Option<Duration>,
            spawn_worker: impl FnOnce(),
        ) -> Acquired {
            let size = layer.drawableSize();
            let mut state = self.state.lock();
            // A resize must cover the new bounds in this refresh, even if the
            // display link beats AppKit's transaction callback to the draw.
            let synchronous =
                presents_with_transaction || state.requested_size().is_some_and(|req| req != size);
            let cold = match &mut *state {
                State::Retiring => return Acquired::Pending,
                State::Idle if synchronous => return Acquired::Synchronous,
                State::Idle => {
                    *state = State::Queued {
                        size,
                        layer: Layer(layer.retain()),
                    };
                    spawn_worker();
                    true
                }
                State::Acquiring { discard, .. } => std::mem::take(discard),
                State::Queued { .. } | State::Complete { .. } => false,
            };
            if synchronous {
                // Cancel queued work, but never race an acquisition already in Metal.
                while matches!(*state, State::Acquiring { .. }) {
                    self.completed.wait(&mut state);
                }
            } else {
                // A fresh request can wait up to the budget. Retrying the
                // same request never pays this wait twice.
                if cold && let Some(budget) = cold_budget {
                    self.completed.wait_for(&mut state, budget);
                }
                if !matches!(*state, State::Complete { .. }) {
                    return Acquired::Pending;
                }
            }
            let taken = std::mem::take(&mut *state);
            drop(state);
            match taken {
                State::Complete {
                    drawable: Some(AcquiredDrawable(drawable)),
                    ..
                } => {
                    let texture = drawable.texture();
                    if texture.width() == size.width as usize
                        && texture.height() == size.height as usize
                    {
                        Acquired::Drawable(drawable)
                    } else {
                        Acquired::Synchronous
                    }
                }
                // Metal already attempted this frame. Don't pay a second timeout
                // during a transaction or keep retrying a static scene every tick.
                // The last image remains visible until the next invalidation.
                State::Complete { drawable: None, .. } => Acquired::Failed,
                State::Queued { .. } => Acquired::Synchronous,
                State::Idle | State::Retiring | State::Acquiring { .. } => {
                    unreachable!("waited for completion; request cannot be discarded during a draw")
                }
            }
        }

        #[cfg(test)]
        pub(super) fn is_idle(&self) -> bool {
            matches!(*self.state.lock(), State::Idle)
        }

        #[cfg(test)]
        pub(super) fn is_failed(&self) -> bool {
            matches!(*self.state.lock(), State::Complete { drawable: None, .. })
        }
    }
}

use mailbox::Mailbox;

#[derive(Default)]
enum Schedule {
    // With two drawables, holding one ahead of time can block the next request.
    #[default]
    OnDemand,
    Prefetch,
}

#[derive(Default)]
pub(crate) struct DrawableRequest {
    schedule: Schedule,
    worker: OnceCell<DedicatedExecutor>,
    mailbox: Arc<Mailbox>,
}

impl DrawableRequest {
    pub(crate) fn for_window() -> Option<Self> {
        Self::with_schedule(std::env::var("GPUI_METAL_ACQUISITION").ok().as_deref())
    }

    fn with_schedule(mode: Option<&str>) -> Option<Self> {
        let schedule = match mode {
            Some("synchronous") => return None,
            Some("background") => Schedule::Prefetch,
            _ => Schedule::OnDemand,
        };
        Some(Self {
            schedule,
            ..Self::default()
        })
    }

    fn spawn_worker(&self, executor: &BackgroundExecutor) {
        let worker = self.worker.get_or_init(|| {
            let worker = DedicatedExecutor::new(&executor.scheduler_executor());
            if !executor.is_test() {
                worker.spawn(async {
                    // SAFETY: This only sets the current dedicated worker's QoS.
                    unsafe {
                        libc::pthread_set_qos_class_self_np(
                            libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
                            0,
                        );
                    }
                }).detach();
            }
            worker
        });
        let mailbox = self.mailbox.clone();
        worker
            .spawn(async move {
                // Include the release of the layer and any unwanted drawable.
                autoreleasepool(move |_| {
                    if let Some(acquisition) = mailbox.begin() {
                        acquisition.run();
                    }
                });
            })
            .detach();
    }

    pub(crate) fn prefetch(&self, layer: &CAMetalLayer, executor: &BackgroundExecutor) {
        if matches!(self.schedule, Schedule::Prefetch) {
            self.mailbox
                .queue_if_idle(layer, || self.spawn_worker(executor));
        }
    }

    pub(crate) fn discard(&self) {
        self.mailbox.discard();
    }

    pub(crate) fn retire(&self) {
        self.mailbox.retire();
    }

    pub(crate) fn for_draw(
        &self,
        renderer: &MetalRenderer,
        executor: &BackgroundExecutor,
    ) -> Acquired {
        let layer = renderer.layer().expect("window renderer has a layer");
        let cold_budget = (!executor.is_test()).then_some(COLD_BUDGET);
        self.mailbox.take_for_draw(
            layer,
            renderer.presents_with_transaction(),
            cold_budget,
            || self.spawn_worker(executor),
        )
    }
}
