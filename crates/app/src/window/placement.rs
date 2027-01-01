use super::titlebar;
use crate::layout::whole_units;
use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use kade_protocol::api::window::geometry::{INITIAL_HEIGHT, INITIAL_WIDTH};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU16;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Placement {
    display: Option<Uuid>,
    x: i16,
    y: i16,
    width: NonZeroU16,
    height: NonZeroU16,
    mode: Mode,
}

impl Placement {
    pub(crate) const fn cascade(self) -> Self {
        const OFFSET: i16 = 25;
        Self {
            x: self.x.saturating_add(OFFSET),
            y: self.y.saturating_add(OFFSET),
            mode: Mode::Windowed,
            ..self
        }
    }

    pub(crate) fn capture(window: &Window, cx: &App) -> Option<Self> {
        let display = window.display(cx)?;
        let bounds = window.window_bounds();
        let mode = match bounds {
            WindowBounds::Fullscreen(_) => Mode::Fullscreen,
            WindowBounds::Maximized(_) => Mode::Maximized,
            WindowBounds::Windowed(_) if window.is_fullscreen() => Mode::Fullscreen,
            WindowBounds::Windowed(_) => Mode::Windowed,
        };
        let frame = bounds.get_bounds();
        let offset = frame.origin - display.bounds().origin;
        Some(Self {
            display: display.uuid().ok(),
            x: whole_units(offset.x.round()).try_into().ok()?,
            y: whole_units(offset.y.round()).try_into().ok()?,
            width: NonZeroU16::new(whole_units(frame.size.width.round()).try_into().ok()?)?,
            height: NonZeroU16::new(whole_units(frame.size.height.round()).try_into().ok()?)?,
            mode,
        })
    }

    pub(crate) fn restore(saved: Option<Self>, cx: &App) -> (Option<DisplayId>, WindowBounds) {
        let matched = saved.and_then(|placement| {
            let id = placement.display?;
            cx.displays()
                .into_iter()
                .find(|d| d.uuid().ok() == Some(id))
        });
        let center = saved.is_some_and(|p| p.display.is_some()) && matched.is_none();
        if let Some(placement) = saved
            && let Some(display) = matched.or_else(|| cx.primary_display())
        {
            let area = display.visible_bounds();
            if !area.is_empty() {
                let bounds = placement.fit(area, display.bounds().origin, center);
                return (Some(display.id()), bounds);
            }
        }
        let initial = size(px(INITIAL_WIDTH.into()), px(INITIAL_HEIGHT.into()));
        (None, WindowBounds::centered(None, initial, cx))
    }

    fn fit(self, area: Bounds<Pixels>, origin: gpui::Point<Pixels>, center: bool) -> WindowBounds {
        let minimum = titlebar::minimum_size();
        let width = px(self.width.get().into())
            .max(minimum.width)
            .min(area.size.width);
        let height = px(self.height.get().into())
            .max(minimum.height)
            .min(area.size.height);
        let frame = if center {
            Bounds::centered_at(area.center(), size(width, height))
        } else {
            let x = (origin.x + px(self.x.into()))
                .clamp(area.left(), area.left() + (area.size.width - width));
            let y = (origin.y + px(self.y.into()))
                .clamp(area.top(), area.top() + (area.size.height - height));
            Bounds::new(point(x, y), size(width, height))
        };
        match self.mode {
            Mode::Windowed => WindowBounds::Windowed(frame),
            Mode::Maximized => WindowBounds::Maximized(frame),
            Mode::Fullscreen => WindowBounds::Fullscreen(frame),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_stays_in_the_work_area_after_a_monitor_change() {
        let saved = Placement {
            display: None,
            x: 60,
            y: 47,
            width: NonZeroU16::new(850).unwrap(),
            height: NonZeroU16::new(600).unwrap(),
            mode: Mode::Fullscreen,
        };
        let origin = point(px(-1280.), px(90.));
        let area = Bounds::new(point(px(-1270.), px(120.)), size(px(1250.), px(720.)));
        let expected = Bounds::new(point(px(-1220.), px(137.)), size(px(850.), px(600.)));
        assert_eq!(
            saved.fit(area, origin, false),
            WindowBounds::Fullscreen(expected)
        );
        assert_eq!(
            saved.fit(area, origin, true).get_bounds().center(),
            area.center()
        );
        let edge = Placement {
            x: i16::MAX,
            y: i16::MIN,
            ..saved
        };
        let clamped = edge.fit(area, origin, false).get_bounds();
        assert_eq!(clamped.right(), area.right());
        assert_eq!(clamped.top(), area.top());
        let tiny = Bounds::new(origin, size(px(180.), px(90.)));
        assert_eq!(edge.fit(tiny, origin, false).get_bounds(), tiny);
    }
}
