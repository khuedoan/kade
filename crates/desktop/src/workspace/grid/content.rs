mod image;
mod input;
use super::{Cell, Focus, Frame, Surface};
use crate::blocks::terminal;
use crate::blocks::terminal::pane::Pane;
use crate::components::navigation::PaneBounds;
use crate::components::{Metrics, PaneBackground, PaneCursor};
use crate::layout::{self, Tile};
use crate::resume::PanePreferences;
use crate::window::{Desktop, pointer};
use gpui::prelude::*;
use gpui::{Div, Size, div, px, rgb};
use kade_protocol::terminal::Input;

impl Pane {
    pub(super) fn fit_terminal(&mut self, tile: Tile, metrics: &Metrics, viewport: &Viewport) {
        self.terminal_insets = viewport.insets;
        let size = viewport.content_size(tile);

        if let Some(terminal) = &mut self.terminal
            && let Ok(Some(size)) = terminal.resize(size.width, size.height, metrics)
            && let Some(tx) = &mut self.tx
            && tx.try_send(Input::Fit(terminal.geometry(size))).is_ok()
        {
            terminal.mark_size_queued(size);
        }
    }
}

pub(super) struct Viewport {
    insets: Size<f32>,
    padding_x: f32,
    top_padding: f32,
    bottom_padding: f32,
}

fn column_padding(requested: f32, room: f32) -> f32 {
    if room >= 2. * requested {
        return requested;
    }

    (room / 2.).floor().max(0.)
}

fn row_padding(top: f32, bottom: f32, room: f32) -> (f32, f32) {
    if room >= top + bottom {
        return (top, bottom);
    }

    let room = room.max(0.);
    let above = (room / 2.).floor().min(top).max(room - bottom);
    (above, room - above)
}

impl Viewport {
    pub(super) fn content_size(&self, tile: Tile) -> Size<f32> {
        gpui::size(
            layout::logical_pixels(tile.width) - self.insets.width,
            layout::logical_pixels(tile.height) - self.insets.height,
        )
    }

    pub(super) fn new(
        app: &Desktop,
        tile: Tile,
        rect: PaneBounds,
        surface: Surface,
        title_height: f32,
    ) -> Self {
        let terminal = &app.settings.config.terminal;
        let padding = PanePreferences::PADDING;
        let has_header = title_height > 0.;
        let border = surface.border();

        let inset = app
            .workspace
            .panes
            .get(&tile.id)
            .and_then(|pane| pane.screen()?.program_padding());
        let padding_x = inset.or(terminal.padding_x).unwrap_or(padding);
        let padding_y = inset.or(terminal.padding_y);
        let top_padding = padding_y.unwrap_or(if has_header && !app.settings.pane_style.compact {
            5.
        } else {
            padding
        });
        let bottom_padding = if surface == Surface::Floating {
            top_padding
        } else {
            padding_y.unwrap_or(padding)
        };

        let metrics = &app.settings.terminal_metrics;
        let borders = 2. * border;
        let horizontal = layout::logical_pixels(rect.width()) - borders - metrics.cell_width;
        let vertical =
            layout::logical_pixels(rect.height()) - borders - title_height - metrics.line_height;
        let padding_x = column_padding(padding_x, horizontal);
        let (top_padding, bottom_padding) = row_padding(top_padding, bottom_padding, vertical);

        let sides = 2. * (padding_x + border);
        let insets = gpui::size(
            layout::logical_pixels(tile.width - rect.width().max(1)) + sides,
            layout::logical_pixels(tile.height - rect.height().max(1))
                + title_height
                + top_padding
                + bottom_padding
                + borders,
        );

        Self {
            insets,
            padding_x,
            top_padding,
            bottom_padding,
        }
    }
}
