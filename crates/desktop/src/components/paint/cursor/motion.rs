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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};
    use kade_config::theme::CursorStyle;

    fn cell(column: u16, row: u16, width: u16) -> Bounds<Pixels> {
        Bounds::new(
            point(px(f32::from(column) * 9.), px(f32::from(row) * 18.)),
            size(px(f32::from(width) * 9.), px(18.)),
        )
    }

    fn view() -> View {
        View {
            bounds: cell(0, 0, 80),
            cell_size: cell(0, 0, 1).size,
            scale: 1.,
            shape: PaneCursor::Active(CursorStyle::Block),
            effect: CursorEffect::Trail,
        }
    }

    #[test]
    fn echoes_preserve_wide_cells_and_expire_without_further_output() {
        let view = view();
        let wide = cell(2, 0, 2);
        let initial = Playback::sample(None, view, wide, 0);
        assert!(initial.echoes(0).iter().all(Option::is_none));

        let cursor = cell(4, 0, 1);
        let moved = Playback::sample(Some(initial), view, cursor, 30);
        let [Some(start), None, None, None] = moved.echoes(30) else {
            panic!("one echo at departure");
        };
        assert_eq!(start.bounds, wide);
        let [Some(mid), None, None, None] = moved.echoes(120) else {
            panic!("one echo during the fade");
        };
        assert!((mid.remaining - 0.5).abs() < f32::EPSILON);
        assert!(moved.echoes(210).iter().all(Option::is_none));
    }

    #[test]
    fn continuous_output_keeps_four_departures_and_large_jumps_clear_them() {
        let view = view();
        let mut track = Playback::sample(None, view, cell(0, 0, 1), 0);
        for col in 1..=12 {
            track = Playback::sample(Some(track), view, cell(col, 0, 1), u64::from(col));
        }
        assert_eq!(
            track.echoes(12).map(|echo| echo.map(|echo| echo.bounds)),
            [11, 10, 9, 8].map(|col| Some(cell(col, 0, 1)))
        );
        let wrapped = Playback::sample(Some(track), view, cell(0, 1, 1), 13);
        assert!(wrapped.echoes(13).iter().all(Option::is_none));
    }

    #[test]
    fn viewport_and_scale_changes_start_at_the_current_cell() {
        let view = view();
        let initial = Playback::sample(None, view, cell(1, 0, 1), 0);
        let moved = Playback::sample(Some(initial), view, cell(2, 0, 1), 1);
        let new_view = View { scale: 2., ..view };
        let resized = Playback::sample(Some(moved), new_view, cell(3, 0, 1), 2);
        assert!(resized.echoes(2).iter().all(Option::is_none));
    }
}
