use super::grid::ScrollDrag;
use super::split_resize::{self, SplitDrag};
use crate::components::WORKSPACE_SIDEBAR_WIDTH;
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
use kade_client::PaneId;
use std::mem;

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

impl Desktop {
    pub(super) fn cancel_shared_drag(&mut self) {
        let shared = match self.input.drag.pane {
            Some(PaneDrag::Floating(_)) => true,
            Some(PaneDrag::Split(drag)) => self
                .workspace
                .file_panes
                .terminal_divider(drag.preview())
                .is_some(),
            Some(PaneDrag::Scroll(_) | PaneDrag::Sidebar(_)) | None => false,
        };

        if shared {
            self.cancel_pane_drag();
        }
    }

    pub(crate) fn pane_drag_controls(&self, body: Div, cx: &Context<Self>) -> Div {
        let mouse_move = cx.listener(|app, event: &MouseMoveEvent, w, cx| {
            let Some(drag) = &mut app.input.drag.pane else {
                return;
            };

            cx.stop_propagation();
            if event
                .pressed_button
                .is_none_or(|button| !drag.accepts(button))
            {
                app.cancel_pane_drag();
                cx.notify();
                return;
            }

            match drag {
                PaneDrag::Scroll(scroll) => {
                    app.input.drag.pane =
                        scroll.move_to(app, event.position.y).map(PaneDrag::Scroll);
                }
                PaneDrag::Sidebar(sidebar) => {
                    if !sidebar.drag_to(event.position, Self::window_width(w)) {
                        return;
                    }

                    app.grid.pane_viewport.size = app.dims(w, cx);
                    app.fit_drag_terminals();
                }
                PaneDrag::Split(split) => {
                    if !split.drag_to(event.position, event.modifiers) {
                        return;
                    }

                    app.fit_drag_terminals();
                }
                PaneDrag::Floating(float) => {
                    let next = float.tile_at(
                        event.position,
                        Tile::floating_area(app.grid.pane_viewport.size),
                    );
                    let previous = mem::replace(&mut float.preview, next);
                    if next == previous {
                        return;
                    }

                    if (next.width, next.height) != (previous.width, previous.height) {
                        app.fit_drag_terminals();
                    }
                }
            }

            cx.notify();
        });

        let mouse_up = cx.listener(Self::finish_pane_drag);

        let body = body.child(
            canvas(
                |_, _, _| (),
                move |_, (), w, _| {
                    w.on_mouse_event(move |event, phase, w, cx| {
                        if phase == DispatchPhase::Capture {
                            mouse_move(event, w, cx);
                        }
                    });

                    w.on_mouse_event(move |event, phase, w, cx| {
                        if phase == DispatchPhase::Capture {
                            mouse_up(event, w, cx);
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        );

        self.input.drag_cursor(body)
    }

    fn finish_pane_drag(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self
            .input
            .drag
            .pane
            .take_if(|drag| drag.accepts(event.button))
        else {
            return;
        };

        cx.stop_propagation();
        match drag {
            PaneDrag::Scroll(scroll) => {
                scroll.move_to(self, event.position.y);
            }
            PaneDrag::Sidebar(sidebar) => {
                let configured = self.settings.config.workspace.sidebar_width;
                let reset = configured.unwrap_or(WORKSPACE_SIDEBAR_WIDTH);
                let width = sidebar.release(event, Self::window_width(w), reset);
                if let Some(width) = width {
                    return self.set_sidebar_width(width, cx);
                }
            }
            PaneDrag::Split(split) => {
                let offset = split.release(event);
                return self.commit_split(split, offset, cx);
            }
            PaneDrag::Floating(mut float) => {
                let size = self.grid.pane_viewport.size;
                let tile = float.tile_at(event.position, Tile::floating_area(size));
                if tile != float.tile
                    && self
                        .workspace
                        .layout()
                        .floating_tile(tile.id, size.0, size.1)
                        == Some(float.tile)
                {
                    self.commit_floating_drag(float.tile, tile);
                }

                if (float.preview.width, float.preview.height) != (tile.width, tile.height) {
                    self.fit_drag_terminals();
                }
            }
        }

        cx.notify();
    }

    pub(crate) fn start_floating_drag(
        &mut self,
        id: PaneId,
        edge: Option<ResizeEdge>,
        event: &MouseDownEvent,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let (width, height) = self.dims(w, cx);
        if self.workspace.can_edit_floating()
            && let Some(tile) = self.workspace.layout().floating_tile(id, width, height)
        {
            self.focus_id(id, cx);
            self.input.drag.pane = Some(PaneDrag::Floating(FloatingDrag {
                tile,
                preview: tile,
                start: event.position,
                gesture: edge.map_or(Gesture::Move, Gesture::Edge),
                button: event.button,
            }));
            cx.stop_propagation();
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn drag(tile: Tile, gesture: Gesture) -> FloatingDrag {
        FloatingDrag {
            tile,
            preview: tile,
            start: Point::default(),
            gesture,
            button: MouseButton::Left,
        }
    }

    #[test]
    fn lean_floating_edges() {
        for line in include_str!("../../tests/fixtures/floating-edges.tsv").lines() {
            let [span, start, size, delta, x, y, width, height, right, bottom]: [i32; 10] = line
                .split('\t')
                .map(|n| n.parse().unwrap())
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();

            let tile = Tile {
                id: crate::test_pane(1),
                x: start,
                y: start,
                width: size,
                height: size,
            };

            let pixels = px(layout::logical_pixels(delta));
            let resize = |edge| {
                drag(tile, Gesture::Resize(edge))
                    .tile_at(point(pixels, pixels), PaneBounds::new(span, span))
            };

            assert_eq!(
                resize(ResizeEdge::TopLeft),
                Tile {
                    x,
                    y,
                    width,
                    height,
                    ..tile
                },
                "{line}"
            );

            assert_eq!(
                resize(ResizeEdge::BottomRight),
                Tile {
                    width: right,
                    height: bottom,
                    ..tile
                },
                "{line}"
            );
        }
    }

    #[test]
    fn the_first_clear_motion_along_or_across_a_float_edge_locks_the_gesture() {
        let small = point(px(1.), px(2.));
        let down = point(px(1.), px(12.));
        let right = point(px(14.), px(1.));

        for edge in [
            ResizeEdge::Left,
            ResizeEdge::Right,
            ResizeEdge::Top,
            ResizeEdge::Bottom,
        ] {
            let (along, across) = if matches!(edge, ResizeEdge::Top | ResizeEdge::Bottom) {
                (right, down)
            } else {
                (down, right)
            };

            let waiting = Gesture::Edge(edge).resolve(small);
            assert!(matches!(waiting, Gesture::Edge(_)));
            assert!(matches!(
                waiting.resolve(along).resolve(across),
                Gesture::Move
            ));
            assert!(matches!(
                waiting.resolve(across).resolve(along),
                Gesture::Resize(_)
            ));
        }

        assert!(matches!(
            Gesture::Edge(ResizeEdge::TopLeft).resolve(down),
            Gesture::Resize(_)
        ));
    }

    #[test]
    fn resizing_a_float_keeps_the_opposite_edges_fixed() {
        let tile = Tile {
            id: crate::test_pane(1),
            x: 100,
            y: 70,
            width: 380,
            height: 260,
        };

        for (edge, expected) in [
            (ResizeEdge::Left, (130, 70, 350, 260)),
            (ResizeEdge::Right, (100, 70, 410, 260)),
            (ResizeEdge::Top, (100, 90, 380, 240)),
            (ResizeEdge::Bottom, (100, 70, 380, 280)),
            (ResizeEdge::TopLeft, (130, 90, 350, 240)),
            (ResizeEdge::TopRight, (100, 90, 410, 240)),
            (ResizeEdge::BottomLeft, (130, 70, 350, 280)),
            (ResizeEdge::BottomRight, (100, 70, 410, 280)),
        ] {
            let resized = drag(tile, Gesture::Edge(edge))
                .tile_at(point(px(30.), px(20.)), PaneBounds::new(800, 600));
            assert_eq!(
                (resized.x, resized.y, resized.width, resized.height),
                expected,
                "{edge:?}"
            );
        }
    }

    #[test]
    fn moving_and_restoring_a_float_use_the_same_space_below_the_window_buttons() {
        use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
        use crate::layout::Layout;

        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        layout.add(&mut pane_ids);
        let id = layout.add(&mut pane_ids);
        layout.toggle_floating(912, 536);

        let tile = Tile {
            id,
            x: 182,
            y: 76,
            width: 220,
            height: 384,
        };
        layout.set_floating_bounds(tile.id, tile.floating_bounds());

        let area = Tile::floating_area((912, 536));
        let top = if cfg!(target_os = "macos") {
            layout::whole_units(WINDOW_CONTROLS_HEIGHT)
        } else {
            0
        };

        let delta = point(px(-150.), px(-100.));
        let moved = drag(tile, Gesture::Move).tile_at(delta, area);
        assert_eq!(
            moved,
            Tile {
                x: 32,
                y: top,
                ..tile
            }
        );

        let grown = drag(tile, Gesture::Resize(ResizeEdge::Top)).tile_at(delta, area);
        assert_eq!(grown.y, top);
        assert_eq!(grown.bounds().bottom, tile.bounds().bottom);

        layout.set_floating_bounds(moved.id, Tile { y: 0, ..moved }.floating_bounds());
        assert_eq!(layout.floating_tile(id, 912, 536), Some(moved));
        assert_eq!(
            layout.layers(PaneBounds::new(912, 536), None, None)[1].tiles,
            [moved]
        );

        for h in 1..=256 {
            let short = layout.floating_tile(id, 912, h).unwrap();
            assert!(short.y >= 0 && short.bounds().bottom <= h);
            assert!(short.height >= Tile::MIN_FLOAT_HEIGHT.min(h));
        }
    }

    #[test]
    fn a_drag_only_saves_the_axes_that_changed_on_this_display() {
        let saved = Tile {
            id: crate::test_pane(1),
            x: 410,
            y: 0,
            width: 510,
            height: 680,
        };
        let visible = Tile {
            x: 290,
            y: 44,
            height: 556,
            ..saved
        };

        let horizontal = Tile { x: 190, ..visible };
        let vertical = Tile {
            y: 60,
            height: 540,
            ..visible
        };
        let both = Tile {
            width: 440,
            ..vertical
        };

        let commit = |tile: Tile| tile.keep_untouched_axes(visible, saved.floating_bounds());
        assert_eq!(commit(horizontal), Tile { x: 190, ..saved });
        assert_eq!(
            commit(vertical),
            Tile {
                x: saved.x,
                ..vertical
            }
        );
        assert_eq!(commit(both), both);
        assert_eq!(commit(visible), saved);
    }

    #[test]
    fn extreme_drag_distances_stop_at_the_window_edges() {
        let tile = Tile {
            id: crate::test_pane(1),
            x: 10,
            y: 20,
            width: 300,
            height: 200,
        };
        let mut drag = drag(tile, Gesture::Move);
        let far = point(px(f32::MAX), px(f32::MAX));
        let near = point(px(f32::MIN), px(f32::MIN));
        let window = PaneBounds::new(800, 600);

        let mut moved = tile;
        moved.x = 500;
        moved.y = 400;
        assert_eq!(drag.tile_at(far, window), moved);
        assert_eq!(drag.tile_at(near, window), Tile { x: 0, y: 0, ..tile });

        drag.gesture = Gesture::Edge(ResizeEdge::BottomRight);
        let mut dimensions = |point| {
            let resized = drag.tile_at(point, window);
            assert_eq!((resized.x, resized.y), (tile.x, tile.y));
            (resized.width, resized.height)
        };
        assert_eq!(dimensions(far), (790, 580));
        assert_eq!(dimensions(near), (220, 120));
    }
}
