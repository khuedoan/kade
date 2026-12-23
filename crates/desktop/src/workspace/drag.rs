use super::grid::ScrollDrag;
use super::split_resize::{self, SplitDrag};
use crate::components::navigation::PaneBounds;
use crate::layout::{self, Tile};
use crate::sidebar::resize::SidebarDrag;
use crate::window::input::InputState;
use crate::window::{Desktop, titlebar};
use gpui::prelude::*;
use gpui::{
    DispatchPhase, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ResizeEdge, Window, canvas, div, px,
};

pub(crate) enum PaneDrag {
    Scroll(ScrollDrag),
    Sidebar(SidebarDrag),
    Split(SplitDrag),
    Floating(FloatingDrag),
}

pub(crate) fn moved_past_click(origin: Point<Pixels>, position: Point<Pixels>) -> bool {
    let delta = position - origin;
    delta.x.abs().max(delta.y.abs()) > px(2.)
}

impl PaneDrag {
    fn accepts(&self, button: MouseButton) -> bool {
        let Self::Floating(drag) = self else {
            return button == MouseButton::Left;
        };

        // macOS converts Control-left down and up to right clicks, but motion
        // and a release after lifting Control still report the left button.
        drag.button == button
            || (cfg!(target_os = "macos")
                && drag.button == MouseButton::Right
                && button == MouseButton::Left)
    }
}

pub(crate) struct FloatingDrag {
    tile: Tile,
    pub(super) preview: Tile,

    start: Point<Pixels>,
    gesture: Gesture,
    button: MouseButton,
}

#[derive(Clone, Copy)]
enum Gesture {
    Move,
    Edge(ResizeEdge),
    Resize(ResizeEdge),
}

impl Gesture {
    const fn edge(self) -> Option<ResizeEdge> {
        match self {
            Self::Move => None,
            Self::Edge(edge) | Self::Resize(edge) => Some(edge),
        }
    }

    fn resolve(self, delta: Point<Pixels>) -> Self {
        let Self::Edge(edge) = self else { return self };

        let x = delta.x.abs();
        let y = delta.y.abs();
        let (along, across) = match edge {
            ResizeEdge::Top | ResizeEdge::Bottom => (x, y),
            ResizeEdge::Left | ResizeEdge::Right => (y, x),
            _ => return Self::Resize(edge),
        };

        if along.max(across) < px(3.) {
            self
        } else if along > across * 2. {
            Self::Move
        } else {
            Self::Resize(edge)
        }
    }
}

fn resize_start(start: i32, size: i32, delta: i32, limit: i32, minimum: i32) -> (i32, i32) {
    let end = start + size;
    let start = start
        .saturating_add(delta)
        .clamp(limit, (end - minimum).max(limit));
    (start, end - start)
}

fn resize_end(size: i32, delta: i32, available: i32, minimum: i32) -> i32 {
    let max = available.max(1);
    size.saturating_add(delta).clamp(minimum.min(max), max)
}

impl FloatingDrag {
    fn tile_at(&mut self, position: Point<Pixels>, area: PaneBounds) -> Tile {
        let delta = position - self.start;
        self.gesture = self.gesture.resolve(delta);
        if matches!(self.gesture, Gesture::Edge(_)) {
            return self.tile;
        }

        let dx = layout::whole_units(delta.x.round());
        let dy = layout::whole_units(delta.y.round());
        let mut tile = self.tile;

        if let Some(edge) = self.gesture.edge() {
            use ResizeEdge::{
                Bottom, BottomLeft, BottomRight, Left, Right, Top, TopLeft, TopRight,
            };

            if matches!(edge, TopLeft | Left | BottomLeft) {
                (tile.x, tile.width) =
                    resize_start(tile.x, tile.width, dx, area.left, Tile::MIN_FLOAT_WIDTH);
            } else if matches!(edge, TopRight | Right | BottomRight) {
                tile.width = resize_end(tile.width, dx, area.right - tile.x, Tile::MIN_FLOAT_WIDTH);
            }

            if matches!(edge, TopLeft | Top | TopRight) {
                (tile.y, tile.height) =
                    resize_start(tile.y, tile.height, dy, area.top, Tile::MIN_FLOAT_HEIGHT);
            } else if matches!(edge, BottomLeft | Bottom | BottomRight) {
                tile.height = resize_end(
                    tile.height,
                    dy,
                    area.bottom - tile.y,
                    Tile::MIN_FLOAT_HEIGHT,
                );
            }
        } else {
            tile.x = tile
                .x
                .saturating_add(dx)
                .clamp(area.left, (area.right - tile.width).max(area.left));
            tile.y = tile
                .y
                .saturating_add(dy)
                .clamp(area.top, (area.bottom - tile.height).max(area.top));
        }

        tile
    }
}

impl InputState {
    fn drag_cursor(&self, body: Div) -> Div {
        let overlay = div().absolute().inset_0();

        match &self.drag.pane {
            Some(PaneDrag::Floating(drag)) => body.child(match drag.gesture.edge() {
                Some(edge) => overlay.cursor(titlebar::resize_cursor(edge)),
                None => overlay.cursor_move(),
            }),
            Some(PaneDrag::Split(drag)) => {
                body.child(split_resize::cursor(overlay, drag.preview().axis))
            }
            Some(PaneDrag::Sidebar(_)) => body.child(overlay.cursor_col_resize()),
            Some(PaneDrag::Scroll(_)) | None => body,
        }
    }
}
