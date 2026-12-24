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

#[cfg(test)]
mod tests {
    use super::{PaneMinimap, WindowView};
    use kade_protocol::api::window::{FloatingBounds, FloatingPane};
    use serde_json::json;

    fn split() -> WindowView {
        serde_json::from_value(json!({
            "id": "1".repeat(32), "focused_block_id": "3".repeat(32), "is_active": true,
            "layout": {
                "name":"Editor", "blocks":["2".repeat(32), "3".repeat(32)],
                "tree":{"k":"s","d":"x","r":0.25,"a":{"k":"p","i":0},"b":{"k":"p","i":1}}
            }
        }))
        .unwrap()
    }

    #[test]
    fn local_focus_and_floating_layers_invalidate_the_cached_map() {
        let mut tab = split();
        let map = PaneMinimap::new(&tab, None).unwrap().into_owned();
        assert_eq!(map.description(), "Pane 2 of 2");
        let tiles = map.tiles(800, 600).unwrap();
        assert_eq!(tiles.len(), 2);
        assert_eq!(
            (tiles[0].width, tiles[1].x, tiles[1].width),
            (200, 200, 600)
        );
        let local = PaneMinimap::new(&tab, Some(tab.layout.blocks[0])).unwrap();
        assert_eq!(local.description(), "Pane 1 of 2");
        assert!(local != map);
        tab.layout.floating.push(FloatingPane {
            pane: 1,
            splits: Vec::new(),
            bounds: FloatingBounds {
                x: 100,
                y: 120,
                width: 300,
                height: 200,
            },
            minimized: false,
        });
        let floating = PaneMinimap::new(&tab, None).unwrap();
        assert!(floating != map);
        let tiles = floating.tiles(800, 600).unwrap();
        assert_eq!(tiles[0].width, 800);
        assert_eq!((tiles[1].x, tiles[1].y, tiles[1].width), (100, 120, 300));
        tab.layout.floating[0].minimized = true;
        assert_eq!(
            PaneMinimap::new(&tab, None)
                .unwrap()
                .tiles(800, 600)
                .unwrap()
                .len(),
            1
        );
    }
}
