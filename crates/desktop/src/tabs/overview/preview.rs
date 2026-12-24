//! Cache only visible terminal contents. The title, focus and drag state stay live.

use crate::blocks::terminal::Frame;
use crate::components;
use crate::components::{Metrics, PaneStyle, TextLayers, Viewport};
use crate::layout::{self, Tile};
#[cfg(feature = "visual-tests")]
use crate::scene::Paints;
use crate::theme::Ui;
use crate::window::Desktop;
use crate::window::render::cache;
use gpui::prelude::*;
use gpui::{App, Bounds, Pixels, Window, canvas, div, fill, point, px, rgb, size};
use kade_protocol::WindowId;
use kade_protocol::terminal::GridSize;

pub(super) fn on_host(ui: Ui, directory: Option<&str>) -> impl IntoElement + use<> {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .overflow_hidden()
        .text_color(rgb(ui.muted))
        .child("On host")
        .when_some(directory, |row, path| {
            row.child(div().truncate().child(path.to_owned()))
        })
}

pub(super) fn terminal(
    target: WindowId,
    dimensions: (i32, i32),
    cx: &Context<Desktop>,
) -> impl IntoElement + use<> {
    canvas(
        cx.processor(move |app, bounds: Bounds<_>, window, cx| {
            if !bounds.intersects(&window.content_mask().bounds) {
                return None;
            }

            let index = app.workspace.tabs().position(target)?;
            #[cfg(feature = "visual-tests")]
            let paints = app.workspace.surface_paints();
            #[cfg(feature = "visual-tests")]
            let snapshot = Paints::with_rows(paints.as_ref(), window, |w| {
                Snapshot::sample(app, index, dimensions, w, cx)
            });
            #[cfg(not(feature = "visual-tests"))]
            let snapshot = Snapshot::sample(app, index, dimensions, window, cx);
            Some(cache::prepare(snapshot, bounds, window, cx))
        }),
        |_, child, window, cx| {
            if let Some(mut child) = child {
                child.paint(window, cx);
            }
        },
    )
    .w_full()
    .flex_1()
    .min_h_0()
}

struct Pane {
    tile: Tile,
    frame: Frame<Viewport>,
}

impl PartialEq for Pane {
    fn eq(&self, other: &Self) -> bool {
        let Frame {
            screen,
            dimensions,
            scroll_offset,
        } = &self.frame;

        self.tile == other.tile
            && *dimensions == other.frame.dimensions
            && scroll_offset.to_bits() == other.frame.scroll_offset.to_bits()
            && *screen == other.frame.screen
    }
}

#[derive(PartialEq)]
struct Snapshot {
    dimensions: (i32, i32),
    scale_bits: u32,
    metrics: Metrics,
    ui: Ui,
    panes: Vec<Pane>,
    #[cfg(feature = "scene")]
    counter: super::probe::Counter,
}

impl Snapshot {
    fn sample(
        app: &mut Desktop,
        index: usize,
        (width, height): (i32, i32),
        window: &mut Window,
        cx: &Context<Desktop>,
    ) -> Self {
        let mut clock = app.grid.pane_clock.frame(false);
        let tab = &app.workspace.tabs()[index];
        #[cfg(feature = "scene")]
        let tab_id = tab.id;
        let mut panes = Vec::new();
        for tile in tab.layout.display_tiles(width, height) {
            if let Some(terminal) = app.workspace.screen_mut(tile.id)
                && let Ok(frame) = clock.terminal(terminal)
            {
                panes.push(Pane {
                    tile,
                    frame: frame.capture(window),
                });
            }
        }

        app.grid.schedule_preview(&clock, cx);

        Self {
            dimensions: (width, height),
            scale_bits: window.scale_factor().to_bits(),
            metrics: app.settings.terminal_metrics.clone(),
            ui: app.settings.ui(),
            panes,
            #[cfg(feature = "scene")]
            counter: app
                .overlay
                .tab_overview
                .as_ref()
                .expect("open overview")
                .paints
                .for_tab(tab_id),
        }
    }
}

impl cache::Image for Snapshot {
    fn paint(&self, bounds: Bounds<Pixels>, w: &mut Window, cx: &mut App) {
        let (width, height) = self.dimensions;
        let ui = self.ui;
        let metrics = &self.metrics;
        let sx = f32::from(bounds.size.width) / layout::logical_pixels(width);
        let sy = f32::from(bounds.size.height) / layout::logical_pixels(height);

        #[cfg(feature = "visual-tests")]
        let text_layers = if self.counter.is_reference() {
            TextLayers::PerSpan
        } else {
            TextLayers::GroupPlainRows
        };
        #[cfg(not(feature = "visual-tests"))]
        let text_layers = TextLayers::GroupPlainRows;

        for Pane { tile, frame } in &self.panes {
            let tw = layout::logical_pixels(tile.width).mul_add(sx, -2.);
            let th = layout::logical_pixels(tile.height).mul_add(sy, -2.);
            if tw < 2. || th < 2. {
                continue;
            }

            let origin = bounds.origin
                + point(
                    px(layout::logical_pixels(tile.x).mul_add(sx, 1.)),
                    px(layout::logical_pixels(tile.y).mul_add(sy, 1.)),
                );
            let area = Bounds::new(origin, size(px(tw), px(th)));
            let Some(screen) = frame.visible_screen() else {
                w.paint_quad(fill(area, rgb(ui.canvas)));
                continue;
            };

            let scaled = fit(metrics, frame.dimensions, tw, th);

            let grid = Bounds::new(origin, frame.grid_pixels(&scaled));
            w.paint_quad(fill(area, rgb(screen.background)));
            components::paint(
                ui,
                &frame.screen,
                area.intersect(&grid),
                PaneStyle {
                    text_layers,
                    scroll_offset: frame.scroll_offset * scaled.line_height / metrics.line_height,
                    ..PaneStyle::default()
                },
                &scaled,
                w,
                cx,
            );
        }

        #[cfg(feature = "scene")]
        self.counter.record();
    }
}

fn fit(metrics: &Metrics, grid: GridSize, width: f32, height: f32) -> Metrics {
    let scale = (width / (f32::from(grid.columns) * metrics.cell_width))
        .min(height / (f32::from(grid.rows) * metrics.line_height))
        .min(1.);

    Metrics {
        font_size: metrics.font_size * scale,
        cell_width: metrics.cell_width * scale,
        line_height: metrics.line_height * scale,
        ..metrics.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{Pane, Viewport};
    use crate::blocks::terminal;
    use crate::blocks::terminal::FontSize;
    use crate::layout::Tile;
    use kade_protocol::terminal::GridSize;

    #[test]
    fn a_preview_requires_the_same_tiles_grid_offset_and_immutable_screen() {
        let tile = Tile {
            id: crate::test_pane(17),
            x: 2,
            y: 3,
            width: 400,
            height: 200,
        };
        let frame = terminal::Frame {
            dimensions: GridSize::INITIAL,
            ..terminal::Frame::default()
        };

        let previous = Pane {
            tile,
            frame: frame.clone(),
        };
        let mut next = Pane { tile, frame };
        assert!(previous == next);

        next.tile.x += 1;
        assert!(previous != next);
        next.tile = tile;

        next.frame.dimensions.rows += 1;
        assert!(previous != next);
        next.frame.dimensions = GridSize::INITIAL;

        next.frame.scroll_offset = 0.25;
        assert!(previous != next);
        next.frame.scroll_offset = 0.;

        next.frame.screen = Viewport::default();
        assert!(previous != next);
    }

    #[test]
    fn preview_fits_the_whole_terminal_without_stretching_cells() {
        let base = terminal::font_metrics(FontSize::DEFAULT);
        let frame: terminal::Frame = terminal::Frame {
            dimensions: GridSize::INITIAL,
            scroll_offset: 1.,
            ..terminal::Frame::default()
        };

        for (width, height) in [(320., 100.), (120., 320.)] {
            let metrics = super::fit(&base, frame.dimensions, width, height);
            let grid = frame.grid_pixels(&metrics);
            assert!(f32::from(grid.width) <= width + 0.01);
            assert!(f32::from(grid.height) <= height + 0.01);
            assert_eq!(f32::from(grid.height), 24. * metrics.line_height);

            let scale = metrics.font_size / base.font_size;
            assert!((scale - metrics.line_height / base.line_height).abs() < 0.001);
            assert!((scale - metrics.cell_width / base.cell_width).abs() < 0.001);
        }
    }
}
