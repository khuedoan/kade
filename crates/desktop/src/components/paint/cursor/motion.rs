use super::PaneCursor;
use gpui::{Bounds, Pixels, Size};
use kade_config::theme::CursorEffect;

const LIFETIME_MS: u16 = 180;
pub(super) const MAX_DEPARTURES: usize = 4;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) cell_size: Size<Pixels>,
    pub(super) scale: f32,
    pub(super) shape: PaneCursor,
    pub(super) effect: CursorEffect,
}

#[derive(Clone, Copy)]
struct Departure {
    bounds: Bounds<Pixels>,
    time_ms: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Echo {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) remaining: f32,
}

pub(super) struct Playback {
    view: View,
    latest: Bounds<Pixels>,
    departures: [Option<Departure>; MAX_DEPARTURES],
}

impl Playback {
    pub(super) fn sample(
        previous: Option<Self>,
        view: View,
        bounds: Bounds<Pixels>,
        now_ms: u64,
    ) -> Self {
        let mut track = previous.filter(|old| old.view == view).unwrap_or(Self {
            view,
            latest: bounds,
            departures: [None; MAX_DEPARTURES],
        });
        for departure in &mut track.departures {
            *departure =
                departure.filter(|old| now_ms.saturating_sub(old.time_ms) < u64::from(LIFETIME_MS));
        }

        let delta = bounds.origin - track.latest.origin;
        if delta.x.abs() > view.cell_size.width * 6. || delta.y.abs() > view.cell_size.height {
            track.departures = [None; MAX_DEPARTURES];
        } else if bounds.origin != track.latest.origin {
            track.departures.rotate_right(1);
            track.departures[0] = Some(Departure {
                bounds: track.latest,
                time_ms: now_ms,
            });
        }
        track.latest = bounds;
        track
    }

    pub(super) fn echoes(&self, now_ms: u64) -> [Option<Echo>; MAX_DEPARTURES] {
        self.departures.map(|old| {
            let old = old?;
            let age = u16::try_from(now_ms.saturating_sub(old.time_ms)).ok()?;
            (age < LIFETIME_MS).then(|| Echo {
                bounds: old.bounds,
                remaining: 1. - f32::from(age) / f32::from(LIFETIME_MS),
            })
        })
    }
}
