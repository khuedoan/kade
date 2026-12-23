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
use kade_protocol::WindowId;

struct PickerTab<'a> {
    owner: &'a Desktop,
    target: TabTarget,
}

impl Command {
    const fn local_tab(&self) -> Option<&WindowId> {
        match self {
            Self::OpenTab(target) | Self::MovePane { target, .. } => Some(target),
            _ => None,
        }
    }

    const fn is_tab(&self) -> bool {
        self.local_tab().is_some() || matches!(self, Self::OpenHostTab { .. })
    }

    const fn search_kind(&self) -> Option<&'static str> {
        match self {
            Self::FocusPane(_) => Some("Pane"),
            Self::OpenTab(_) | Self::OpenHostTab { .. } => Some("Tab"),
            Self::OpenSavedHost(_) => Some("Host"),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct PickerTooltip {
    app: WeakEntity<Desktop>,
    target: Command,
}
