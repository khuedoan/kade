use gpui::prelude::*;
use kade_protocol::api::window::{WindowLayout, WindowView};
use std::borrow::Cow;

#[derive(PartialEq)]
pub(super) struct PaneMinimap<'a> {
    layout: Cow<'a, WindowLayout>,
    focus: usize,
}
