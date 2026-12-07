//! Wayland presentation feedback for the optional benchmark recorder.

use crate::linux::{Globals, WaylandClientStatePtr};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};

static RECORDER: OnceLock<Sender<Event>> = OnceLock::new();

pub enum Event {
    Clock(u32),
    Submitted {
        start: Instant,
        end: Instant,
    },
    Presented {
        start: Instant,
        at: Duration,
        refresh: u32,
        sequence: u64,
        flags: u32,
    },
    Discarded {
        start: Instant,
    },
}

/// Install before connecting so the recorder receives the compositor clock ID.
pub fn subscribe() -> Option<Receiver<Event>> {
    let (tx, rx) = mpsc::channel();
    RECORDER.set(tx).ok()?;
    Some(rx)
}

pub(crate) struct Frame {
    recorder: &'static Sender<Event>,
    start: Instant,
}

pub(crate) fn request(globals: &Globals, surface: &WlSurface) -> Option<Frame> {
    let recorder = RECORDER.get()?;
    let start = Instant::now();
    if let Some(presentation) = &globals.presentation {
        presentation.feedback(surface, &globals.qh, start);
    }
    Some(Frame { recorder, start })
}

impl Frame {
    pub(crate) fn finish(self, submitted: bool) {
        if submitted {
            let _ = self.recorder.send(Event::Submitted {
                start: self.start,
                end: Instant::now(),
            });
        }
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for WaylandClientStatePtr {
    fn event(
        _: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event
            && let Some(recorder) = RECORDER.get()
        {
            let _ = recorder.send(Event::Clock(clk_id));
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, Instant> for WaylandClientStatePtr {
    fn event(
        _: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        &start: &Instant,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let event = match event {
            wp_presentation_feedback::Event::Presented {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
                refresh,
                seq_hi,
                seq_lo,
                flags,
            } => Event::Presented {
                start,
                at: Duration::new(join(tv_sec_hi, tv_sec_lo), tv_nsec),
                refresh,
                sequence: join(seq_hi, seq_lo),
                flags: flags.into(),
            },
            wp_presentation_feedback::Event::Discarded => Event::Discarded { start },
            _ => return,
        };
        if let Some(recorder) = RECORDER.get() {
            let _ = recorder.send(event);
        }
    }
}

fn join(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}
