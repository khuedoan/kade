//! Optional Metal feedback. Keep the GPUI draw call, GPU completion and
//! presentation as distinct events. An attempt can finish without submitting.

mod readback;

pub use readback::Sample;

use block2::RcBlock;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLCommandBuffer, MTLCommandBufferStatus, MTLDevice, MTLDrawable, MTLTexture};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink, CAMetalDrawable, CAMetalLayer};
use readback::Readback;
use std::{
    ptr::NonNull,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Options {
    /// Keep a separate view display link running while the application is idle.
    pub observe_refresh: bool,
    pub marker: Option<Sample>,
    pub probe: Option<Sample>,
    /// A diagnostic delay to exercise the last, deferred frame after idle.
    pub worker_delay: Duration,
}

pub enum Event {
    Refresh {
        callback: Instant,
        previous: Option<Instant>,
        target: Option<Instant>,
    },
    Acquire {
        start: Instant,
        end: Instant,
        background: bool,
        drawable: Option<u64>,
    },
    Attempt {
        id: u64,
        start: Instant,
        ready: Option<Instant>,
        end: Instant,
        result: Outcome,
    },
    Completed {
        id: u64,
        gpu_start: Option<Instant>,
        gpu_end: Option<Instant>,
        callback: Instant,
        success: bool,
        marker: Option<Vec<u32>>,
        probe: Option<Vec<u32>>,
    },
    Skipped {
        id: u64,
        callback: Instant,
    },
    Presented {
        id: u64,
        at: Option<Instant>,
        callback: Instant,
    },
}

pub enum Outcome {
    Submitted {
        drawable: u64,
        maximum_drawables: usize,
        commit: Instant,
    },
    Deferred,
    Discarded,
}

struct Recorder {
    options: Options,
    events: Sender<Event>,
    next: AtomicU64,
}

static TRACE: OnceLock<Recorder> = OnceLock::new();

pub fn subscribe(options: Options) -> Option<Receiver<Event>> {
    let (events, receiver) = mpsc::channel();
    TRACE
        .set(Recorder {
            options,
            events,
            next: AtomicU64::new(1),
        })
        .ok()?;
    Some(receiver)
}

pub fn observe_refresh() -> bool {
    TRACE.get().is_some_and(|r| r.options.observe_refresh)
}

pub(crate) fn reads_pixels() -> bool {
    TRACE
        .get()
        .is_some_and(|r| r.options.marker.is_some() || r.options.probe.is_some())
}

pub(crate) fn refresh(link: &CADisplayLink) {
    if let Some(recorder) = TRACE.get() {
        let callback = Instant::now();
        let clock = HostClock::sample();
        let _ = recorder.events.send(Event::Refresh {
            callback,
            previous: clock.convert(link.timestamp()),
            target: clock.convert(link.targetTimestamp()),
        });
    }
}

/// Core Animation and Metal report absolute seconds on the host clock.
/// Convert at the callback, separately from the time the callback arrived.
struct HostClock {
    host: f64,
    instant: Instant,
    uncertainty: Duration,
}

impl HostClock {
    fn sample() -> Self {
        let before = Instant::now();
        let host = CACurrentMediaTime();
        let uncertainty = before.elapsed();
        Self {
            host,
            instant: before + uncertainty / 2,
            uncertainty,
        }
    }

    fn convert(&self, seconds: f64) -> Option<Instant> {
        // A drawable skipped by the compositor reports zero. Discard a
        // preempted clock sample rather than claiming sub-frame accuracy.
        if seconds <= 0. || self.uncertainty > Duration::from_micros(100) {
            return None;
        }
        let delta = Duration::try_from_secs_f64((seconds - self.host).abs()).ok()?;
        if seconds < self.host {
            self.instant.checked_sub(delta)
        } else {
            self.instant.checked_add(delta)
        }
    }
}

pub fn acquire(
    layer: &CAMetalLayer,
    background: bool,
) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
    let Some(recorder) = TRACE.get() else {
        return layer.nextDrawable();
    };
    if background && !recorder.options.worker_delay.is_zero() {
        std::thread::sleep(recorder.options.worker_delay);
    }
    let start = Instant::now();
    let drawable = layer.nextDrawable();
    let _ = recorder.events.send(Event::Acquire {
        start,
        end: Instant::now(),
        background,
        drawable: drawable.as_ref().map(|d| d.drawableID() as u64),
    });
    drawable
}

pub struct Attempt {
    id: u64,
    start: Instant,
    ready: Option<Instant>,
    result: Outcome,
}

impl Attempt {
    pub fn begin() -> Self {
        let id = TRACE
            .get()
            .map_or(0, |r| r.next.fetch_add(1, Ordering::Relaxed));
        Self {
            id,
            start: Instant::now(),
            ready: None,
            result: Outcome::Discarded,
        }
    }

    pub fn defer(&mut self) {
        self.result = Outcome::Deferred;
    }

    pub(crate) fn ready(&mut self) {
        self.ready = Some(Instant::now());
    }

    pub(crate) fn observe(
        &mut self,
        device: &ProtocolObject<dyn MTLDevice>,
        drawable: &ProtocolObject<dyn CAMetalDrawable>,
        texture: &ProtocolObject<dyn MTLTexture>,
        commands: &ProtocolObject<dyn MTLCommandBuffer>,
    ) {
        let Some(recorder) = TRACE.get() else { return };
        let id = self.id;
        let encode = |sample| Readback::encode(sample, device, texture, commands);
        let marker = recorder.options.marker.and_then(encode);
        let probe = recorder.options.probe.and_then(encode);

        let completed = RcBlock::new(
            move |buffer: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
                let callback = Instant::now();
                let clock = HostClock::sample();
                // SAFETY: Metal passes the completed command buffer for this callback.
                let buffer = unsafe { buffer.as_ref() };
                let success = buffer.status() == MTLCommandBufferStatus::Completed;
                let read = |region: &Readback| success.then(|| region.pixels());
                let _ = recorder.events.send(Event::Completed {
                    id,
                    gpu_start: clock.convert(buffer.GPUStartTime()),
                    gpu_end: clock.convert(buffer.GPUEndTime()),
                    callback,
                    success,
                    marker: marker.as_ref().and_then(read),
                    probe: probe.as_ref().and_then(read),
                });
            },
        );
        let presented = RcBlock::new(move |drawable: NonNull<ProtocolObject<dyn MTLDrawable>>| {
            let callback = Instant::now();
            // SAFETY: Metal keeps the presented drawable alive throughout this call.
            let seconds = unsafe { drawable.as_ref() }.presentedTime();
            let feedback = if seconds == 0. {
                Event::Skipped { id, callback }
            } else {
                Event::Presented {
                    id,
                    at: HostClock::sample().convert(seconds),
                    callback,
                }
            };
            let _ = recorder.events.send(feedback);
        });

        // SAFETY: Both handlers are copied by Metal and own their captured
        // state. Neither retains the drawable or the command buffer.
        unsafe {
            commands.addCompletedHandler(RcBlock::as_ptr(&completed));
            drawable.addPresentedHandler(RcBlock::as_ptr(&presented));
        }
    }

    pub(crate) fn committing(&mut self, drawable: &ProtocolObject<dyn CAMetalDrawable>) {
        self.result = Outcome::Submitted {
            drawable: drawable.drawableID() as u64,
            maximum_drawables: drawable.layer().maximumDrawableCount(),
            commit: Instant::now(),
        };
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if let Some(recorder) = TRACE.get() {
            let _ = recorder.events.send(Event::Attempt {
                id: self.id,
                start: self.start,
                ready: self.ready,
                end: Instant::now(),
                result: std::mem::replace(&mut self.result, Outcome::Discarded),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_drawables_and_missing_times_never_become_presentations() {
        let now = Instant::now();
        let mut clock = HostClock {
            host: 12.,
            instant: now,
            uncertainty: Duration::ZERO,
        };
        assert_eq!(clock.convert(0.), None);
        assert_eq!(clock.convert(f64::NAN), None);
        assert_eq!(
            clock.convert(11.999),
            now.checked_sub(Duration::from_millis(1))
        );
        assert_eq!(
            clock.convert(12.004),
            now.checked_add(Duration::from_millis(4))
        );
        clock.uncertainty = Duration::from_millis(1);
        assert_eq!(clock.convert(12.), None);
    }
}
