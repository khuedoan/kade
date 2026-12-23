use super::host::Header;
use super::minimap::PaneMinimap;
use super::tooltip::TabTooltip;
use crate::components::chrome::{ActivityIndicator, Pressable as _, metrics};
use crate::tabs::drag::{TabDrag, TabTarget};
use gpui::prelude::*;
use kade_protocol::WindowId;
use std::borrow::Cow;

#[derive(PartialEq)]
pub(super) struct Item<'tab> {
    target: WindowId,
    label: Cow<'tab, str>,
    path: Option<Cow<'tab, str>>,
    prefix: &'static str,
    symbol: &'static str,
    minimap: Option<PaneMinimap<'tab>>,
    activity: Option<(ActivityIndicator, Cow<'tab, str>)>,
    selected: bool,
    can_close: bool,
    drag: TabDrag,
}
