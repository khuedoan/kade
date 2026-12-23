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
