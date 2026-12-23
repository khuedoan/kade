mod image;
mod input;
use super::{Cell, Focus, Frame, Surface};
use crate::layout::{self, Tile};
use gpui::prelude::*;
use gpui::{Div, Size, div, px, rgb};

pub(super) struct Viewport {
    insets: Size<f32>,
    padding_x: f32,
    top_padding: f32,
    bottom_padding: f32,
}
