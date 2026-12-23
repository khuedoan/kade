use crate::layout::{Layer, Layout, Tile};
use std::time::{Duration, Instant};

pub(crate) struct LayoutFrame {
    original: Vec<Tile>,
    target: Vec<Tile>,
    reversed: bool,
    pub(super) deadline: Instant,
}
