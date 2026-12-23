use crate::components::chrome::metrics;
use crate::components::navigation::PaneBounds;
use crate::layout::{Layer, Tile, logical_pixels};
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Div, div, px, rgb};
use kade_protocol::BlockId;
use kade_protocol::api::window::{WindowLayout, WindowView};
use std::borrow::Cow;

#[derive(PartialEq)]
pub(super) struct PaneMinimap<'a> {
    layout: Cow<'a, WindowLayout>,
    focus: usize,
}

impl<'a> PaneMinimap<'a> {
    pub(super) fn new(window: &'a WindowView, local: Option<BlockId>) -> Option<Self> {
        if window.layout.blocks.len() < 2 {
            return None;
        }
        let focus = local
            .and_then(|id| window.layout.blocks.iter().position(|&block| block == id))
            .or_else(|| window.focused_index())?;
        Some(Self {
            layout: Cow::Borrowed(&window.layout),
            focus,
        })
    }

    pub(super) fn into_owned(self) -> PaneMinimap<'static> {
        PaneMinimap {
            layout: Cow::Owned(self.layout.into_owned()),
            focus: self.focus,
        }
    }

    pub(super) fn description(&self) -> String {
        format!("Pane {} of {}", self.focus + 1, self.layout.blocks.len())
    }

    fn tiles(&self, width: i32, height: i32) -> Option<Vec<Tile<u8>>> {
        self.layout.validate().ok()?;
        let layers = Layer::for_tree(
            &self.layout.tree,
            &self.layout.floating,
            PaneBounds::new(width, height),
            None,
            None,
        );
        Some(layers.into_iter().flat_map(|layer| layer.tiles).collect())
    }

    pub(super) fn render(&self, ui: Ui, (width, height): (i32, i32)) -> Option<Div> {
        let tiles = self.tiles(width, height)?;
        let inner = metrics::TAB_ICON - 2.;
        let edge = |offset, span: i32| {
            (inner * logical_pixels(offset) / logical_pixels(span.max(1))).round()
        };
        let cells = tiles.into_iter().map(|tile| {
            let left = edge(tile.x, width);
            let top = edge(tile.y, height);
            let right = edge(tile.x + tile.width, width);
            let bottom = edge(tile.y + tile.height, height);
            let selected = usize::from(tile.id) == self.focus;
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px((right - left).max(1.)))
                .h(px((bottom - top).max(1.)))
                .rounded(px(2.))
                .border_1()
                .border_color(rgb(ui.chrome))
                .bg(rgb(if selected { ui.accent } else { ui.muted }))
        });
        Some(
            div()
                .relative()
                .flex_shrink_0()
                .size(px(metrics::TAB_ICON))
                .rounded(px(4.))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(ui.edge))
                .bg(rgb(ui.chrome))
                .children(cells),
        )
    }
}
