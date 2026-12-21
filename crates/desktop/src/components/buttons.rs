use crate::components::chrome;
use crate::components::chrome::{Pressable as _, metrics};
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{
    AnyView, App, Div, ElementId, OperatingSystem, Role, SharedString, Stateful, Svg, Window, div,
    px, rgb, svg,
};
pub(crate) fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(rgb(color))
}
