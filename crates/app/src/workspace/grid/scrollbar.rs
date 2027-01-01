use super::{Cell, Desktop, Frame, PaneClock, PaneDrag, Surface};
use crate::layout;
use gpui::prelude::*;
use gpui::{Div, MouseButton, MouseDownEvent, Pixels, Stateful, div, px, rgb};
use kade_client::PaneId;
use kade_terminal::ScrollbackEdge;

const HOLD_MS: u64 = 750;
const FADE_MS: u16 = 180;

#[derive(Default)]
pub(crate) struct ScrollBar {
    shown: Option<u64>,
}

impl ScrollBar {
    pub(crate) fn reveal(&mut self, clock: &PaneClock) {
        self.shown = Some(clock.elapsed_ms());
    }

    fn opacity(&self, frame: &mut Frame, dragging: bool, reduce_motion: bool) -> f32 {
        if dragging {
            return 1.;
        }
        let Some(start) = self.shown else {
            return 0.;
        };

        let fade = start + HOLD_MS;
        if frame.now_ms < fade {
            frame.wake_at(fade);
            return 1.;
        }

        let remaining = (fade + u64::from(FADE_MS)).saturating_sub(frame.now_ms);
        if reduce_motion || remaining == 0 {
            return 0.;
        }

        frame.animating = true;
        f32::from(u16::try_from(remaining).expect("within the fade interval")) / f32::from(FADE_MS)
    }
}

#[derive(Clone, Copy)]
struct Thumb {
    height: f32,
    travel: f32,
    position: f32,
}

impl Thumb {
    fn new(track: f32, rows: u16, first: f32, last: f32) -> Option<Self> {
        if last <= 0. || track <= 24. {
            return None;
        }

        let rows = f32::from(rows);
        let height = (track * rows / (rows + last)).max(24.).min(track - 1.);
        Some(Self {
            height,
            travel: track - height,
            position: (first / last).clamp(0., 1.),
        })
    }

    fn dragged(self, delta: f32) -> f32 {
        (self.position + delta / self.travel).clamp(0., 1.)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollDrag {
    pub(crate) pane: PaneId,
    start: Pixels,
    previous: Pixels,
    last_row: f32,
    thumb: Thumb,
}

fn row_count(count: u64) -> f32 {
    layout::logical_pixels(i32::try_from(count).unwrap_or(i32::MAX))
}

impl ScrollDrag {
    fn preview(self) -> Thumb {
        Thumb {
            position: self.thumb.dragged(f32::from(self.previous - self.start)),
            ..self.thumb
        }
    }

    pub(in crate::workspace) fn move_to(mut self, app: &mut Desktop, y: Pixels) -> Option<Self> {
        let pane = app.workspace.blocks.terminals.get_mut(&self.pane)?;
        pane.scrollbar.reveal(&app.grid.pane_clock);

        if y == self.previous {
            return Some(self);
        }

        self.previous = y;
        let terminal = pane.screen_mut()?;
        let (first, last) = terminal.scroll_position().ok()?;
        if last == 0 {
            return None;
        }

        let fraction = self.preview().position;
        if fraction <= 0. {
            terminal.scroll_to_edge(ScrollbackEdge::Top);
        } else if fraction >= 1. {
            terminal.scroll_to_edge(ScrollbackEdge::Bottom);
        } else {
            let height = app.settings.terminal_metrics.line_height;
            let delta = fraction.mul_add(self.last_row, -row_count(first));
            let pixels = delta.mul_add(height, -terminal.scroll_offset());
            terminal.scroll_pixels(pixels, height);
        }

        Some(self)
    }
}

impl Cell {
    pub(super) fn scrollbar(
        &self,
        app: &mut Desktop,
        frame: &mut Frame,
        cx: &Context<Desktop>,
    ) -> Option<Stateful<Div>> {
        let id = self.id;
        let drag = match app.input.drag.pane {
            Some(PaneDrag::Scroll(scroll)) if scroll.pane == id => Some(scroll),
            _ => None,
        };

        let pane = app.workspace.blocks.terminals.get_mut(&id)?;
        let terminal = pane.screen_mut()?;
        let (first, last) = terminal.scroll_position().ok()?;
        let position =
            row_count(first) + terminal.scroll_offset() / app.settings.terminal_metrics.line_height;

        let header = self.layout.title_layout.reserved_height(self.layout.header);
        let track = self.border().mul_add(-2., self.height() - header) - 6.;
        let Some(thumb) = Thumb::new(track, terminal.dimensions().rows, position, row_count(last))
        else {
            if drag.is_some() {
                app.input.drag.pane = None;
            }
            return None;
        };

        let thumb = drag.map_or(thumb, ScrollDrag::preview);
        let opacity = pane
            .scrollbar
            .opacity(frame, drag.is_some(), cx.reduce_motion());
        let color = rgb(app.settings.ui().text).opacity(0.68);

        let inset = if self.layout.surface == Surface::Floating {
            4.
        } else {
            0.
        };

        Some(
            div()
                .id(("history-track", id.get()))
                .group("history-track")
                .absolute()
                .top(px(3.))
                .right(px(inset))
                .w(px(10.))
                .h(px(track))
                .on_hover(cx.listener(move |app, inside: &bool, _, cx| {
                    if !inside && let Some(pane) = app.workspace.blocks.terminals.get_mut(&id) {
                        pane.scrollbar.reveal(&app.grid.pane_clock);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .absolute()
                        .top(px((thumb.position * thumb.travel).round()))
                        .w_full()
                        .h(px(thumb.height.round()))
                        .px(px(2.))
                        .cursor_default()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                                app.input.drag.pane = Some(PaneDrag::Scroll(ScrollDrag {
                                    pane: id,
                                    start: event.position.y,
                                    previous: event.position.y,
                                    last_row: row_count(last),
                                    thumb,
                                }));
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .size_full()
                                .rounded_full()
                                .bg(color.opacity(opacity))
                                .group_hover("history-track", |style| style.bg(color)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_tracks_subrows_and_can_reach_both_ends_of_long_history() {
        assert!(Thumb::new(200., 10, 0., 0.).is_none());

        let short = Thumb::new(200., 10, 2.5, 10.).unwrap();
        assert_eq!(short.height, 100.);
        assert_eq!(short.position, 0.25);
        assert_eq!(short.dragged(25.), 0.5);

        let long = Thumb::new(200., 10, 75_000., 100_000.).unwrap();
        assert_eq!(long.height, 24.);
        assert_eq!(long.dragged(-150.), 0.);
        assert_eq!(long.dragged(50.), 1.);
    }

    #[test]
    fn hidden_thumb_stops_requesting_frames() {
        let mut frame = Frame::new(0, true);
        let bar = ScrollBar { shown: Some(0) };

        assert_eq!(bar.opacity(&mut frame, false, true), 1.);
        assert_eq!(frame.next_ms, Some(HOLD_MS));
        assert!(!frame.animating);

        frame.now_ms = HOLD_MS + u64::from(FADE_MS) / 2;
        frame.next_ms = None;
        assert_eq!(bar.opacity(&mut frame, false, true), 0.);
        assert!(!frame.animating);

        assert_eq!(bar.opacity(&mut frame, false, false), 0.5);
        assert!(frame.animating);
        assert_eq!(frame.next_ms, None);

        frame.now_ms += u64::from(FADE_MS) / 2;
        frame.animating = false;
        assert_eq!(bar.opacity(&mut frame, false, false), 0.);
        assert_eq!(bar.opacity(&mut frame, true, true), 1.);
        assert!(!frame.animating);
        assert_eq!(frame.next_ms, None);
    }
}
