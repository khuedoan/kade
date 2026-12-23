mod results;
use super::render::{PickerRows, RowKind};
use crate::actions::{
    Command, ForwardAction, HostAction, NameEntry, Page, Palette, PaletteItems, PaneTarget,
    SessionAction, TabAction,
};
use crate::tabs::drag::{TabDrag, TabTarget};
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{
    App, Div, ElementId, FontWeight, OperatingSystem, SharedString, Stateful, UniformList,
    WeakEntity, Window, div, px, rgb,
};

struct PickerTab<'a> {
    owner: &'a Desktop,
    target: TabTarget,
}

#[derive(Clone)]
struct PickerTooltip {
    app: WeakEntity<Desktop>,
    target: Command,
}
