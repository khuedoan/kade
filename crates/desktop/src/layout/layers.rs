use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::navigation;
use crate::components::navigation::{PaneBounds, SplitDivider};
use crate::layout::{self, Layout};
use kade_client::PaneId;
use kade_protocol::api::window::{FloatingBounds, FloatingPane, SplitRatio, SplitTree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Tile<Id = PaneId> {
    pub(crate) id: Id,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

impl Tile {
    pub(crate) const MIN_FLOAT_WIDTH: i32 = 220;
    pub(crate) const MIN_FLOAT_HEIGHT: i32 = 120;

    pub(crate) fn floating_bounds(self) -> FloatingBounds {
        floating_bounds(self.x, self.y, self.width, self.height)
    }

    pub(crate) fn keep_untouched_axes(mut self, start: Self, saved: FloatingBounds) -> Self {
        if (self.x, self.width) == (start.x, start.width) {
            self.x = i32::from(saved.x);
            self.width = i32::from(saved.width);
        }

        if (self.y, self.height) == (start.y, start.height) {
            self.y = i32::from(saved.y);
            self.height = i32::from(saved.height);
        }

        self
    }

    pub(crate) fn floating_area((width, height): (i32, i32)) -> PaneBounds {
        let mut area = PaneBounds::new(width.max(1), height.max(1));
        if cfg!(target_os = "macos") {
            area.top = layout::whole_units(WINDOW_CONTROLS_HEIGHT)
                .min((area.bottom - Self::MIN_FLOAT_HEIGHT).max(0));
        }
        area
    }
}

impl<Id: Copy> Tile<Id> {
    pub(super) fn floating(id: Id, bounds: FloatingBounds, width: i32, height: i32) -> Self {
        let area = Tile::floating_area((width, height));
        let fit = |size: u16, span: i32, min: i32| i32::from(size).clamp(span.min(min), span);
        let w = fit(bounds.width, area.width(), Tile::MIN_FLOAT_WIDTH);
        let h = fit(bounds.height, area.height(), Tile::MIN_FLOAT_HEIGHT);

        Self {
            id,
            x: i32::from(bounds.x).clamp(area.left, area.right - w),
            y: i32::from(bounds.y).clamp(area.top, area.bottom - h),
            width: w,
            height: h,
        }
    }

    pub(crate) const fn bounds(self) -> PaneBounds {
        PaneBounds {
            left: self.x,
            top: self.y,
            right: self.x + self.width,
            bottom: self.y + self.height,
        }
    }

    const fn from_bounds(id: Id, bounds: PaneBounds) -> Self {
        Self {
            id,
            x: bounds.left,
            y: bounds.top,
            width: bounds.width(),
            height: bounds.height(),
        }
    }
}

pub(super) fn floating_bounds(x: i32, y: i32, width: i32, height: i32) -> FloatingBounds {
    let field = |value: i32| u16::try_from(value.max(0)).unwrap_or(u16::MAX);
    FloatingBounds {
        x: field(x),
        y: field(y),
        width: field(width).max(1),
        height: field(height).max(1),
    }
}

pub(crate) type Divider = SplitDivider<PaneId>;

pub(crate) struct Layer<Id = PaneId> {
    pub(crate) floating: Option<PaneBounds>,
    pub(crate) tiles: Vec<Tile<Id>>,
    pub(crate) dividers: Vec<SplitDivider<Id>>,
}

impl Layout {
    pub(crate) fn resize_divider(&mut self, divider: Divider, offset: i32) -> Option<SplitRatio> {
        let ratio = SplitRatio::at(offset, divider.span());
        self.panes
            .as_mut()?
            .tree
            .resize_divider(divider.first, divider.second, ratio)
            .then_some(ratio)
    }
}

impl<Id: Copy + Eq> Layer<Id> {
    pub(crate) fn for_tree(
        tree: &SplitTree<Id>,
        floating: &[FloatingPane<Id>],
        bounds: PaneBounds,
        preview: Option<Tile<Id>>,
        drag: Option<SplitDivider<Id>>,
    ) -> Vec<Self> {
        let mut layers = Vec::with_capacity(1 + floating.len());
        if let Some(docked) = tree.layer(floating, None) {
            layers.push(Self::arrange(&docked, bounds, false, drag));
        }

        for (index, group) in floating
            .iter()
            .enumerate()
            .filter(|(_, group)| !group.minimized)
        {
            let area = preview
                .filter(|tile| group.contains(tile.id))
                .unwrap_or_else(|| {
                    Tile::floating(group.pane, group.bounds, bounds.width(), bounds.height())
                });

            if group.splits.is_empty() {
                layers.push(Self {
                    floating: Some(area.bounds()),
                    tiles: vec![area],
                    dividers: Vec::new(),
                });
            } else if let Some(tree) = tree.layer(floating, Some(index)) {
                layers.push(Self::arrange(&tree, area.bounds(), true, drag));
            }
        }

        layers
    }

    fn arrange(
        tree: &SplitTree<Id>,
        bounds: PaneBounds,
        floating: bool,
        drag: Option<SplitDivider<Id>>,
    ) -> Self {
        let mut tiles = Vec::new();
        let mut dividers = Vec::new();

        navigation::visit_layout(
            tree,
            bounds,
            |id, bounds| tiles.push(Tile::from_bounds(id, bounds)),
            |divider| {
                if let Some(active) = drag
                    && active.first == divider.first
                    && active.second == divider.second
                {
                    divider.offset = active.offset.clamp(0, divider.span());
                }

                dividers.push(*divider);
            },
        );

        Self {
            floating: floating.then_some(bounds),
            tiles,
            dividers,
        }
    }
}

impl Layer {
    pub(crate) fn single(id: PaneId, bounds: PaneBounds) -> Self {
        Self {
            floating: None,
            tiles: vec![Tile::from_bounds(id, bounds)],
            dividers: Vec::new(),
        }
    }
}

impl Layout {
    /// Paint each layer's split handles before the next floating group.
    pub(crate) fn layers(
        &self,
        bounds: PaneBounds,
        preview: Option<Tile>,
        drag: Option<Divider>,
    ) -> Vec<Layer> {
        let Some(placed) = &self.panes else {
            return Vec::new();
        };

        Layer::for_tree(&placed.tree, &placed.floating, bounds, preview, drag)
    }

    pub(crate) fn display_tiles(&self, width: i32, height: i32) -> Vec<Tile> {
        let mut layers = self
            .layers(PaneBounds::new(width, height), None, None)
            .into_iter();
        let Some(first) = layers.next() else {
            return Vec::new();
        };

        let mut tiles = first.tiles;
        tiles.extend(layers.flat_map(|layer| layer.tiles));
        tiles
    }
}
