use super::Surface;
use crate::layout::{self, Layout, Tile};
use gpui::{App, Bounds, Div, Edges, Pixels, Point, Window, point, px};
use kade_client::PaneId;
use kade_protocol::api::window::{PanePlacement, SplitPolicy};

pub(crate) struct DropTarget {
    pub(crate) pane: PaneId,
    pub(crate) placement: PanePlacement,
    bounds: Bounds<Pixels>,
    joined: Edges<bool>,
}
