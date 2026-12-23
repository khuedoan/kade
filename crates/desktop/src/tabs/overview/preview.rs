//! Cache only visible terminal contents. The title, focus and drag state stay live.

use crate::blocks::terminal::Frame;
use crate::components::{Metrics, PaneStyle, TextLayers, Viewport};
use crate::layout::{self, Tile};
use crate::theme::Ui;
use gpui::prelude::*;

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
