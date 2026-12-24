mod machines;

use crate::actions::{Command, Confirmation, HostAction, NameEntry, Page, Palette, PaletteItems};
use crate::activity::ActivityPanel;
use crate::components::buttons::Tool;
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::{buttons, chrome, navigation, query_field};
use crate::settings::Settings;
use crate::sidebar::menu;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{Div, MouseButton, Pixels, Role, Window, div, point, px, rgb, rgba};
use kade_config::Prompt;
use kade_protocol::api::client::prompt::{Choice, Pick};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowKind {
    Inline,
    Stacked,
    Session,
    Action,
}

#[derive(Clone, Copy)]
pub(super) struct PickerRows {
    pub(super) kind: RowKind,
    pub(super) anchored: bool,
    extra_height: f32,
}

impl PickerRows {
    pub(super) const fn height(self) -> f32 {
        match (self.anchored, self.kind) {
            (true, _) => 28.,
            (false, RowKind::Stacked) => 50.,
            (false, _) => 34.,
        }
    }
}

struct MenuSize {
    width: Pixels,
    height: Pixels,
    rows: PickerRows,
}

fn qr_size(w: &Window) -> Option<Pixels> {
    let viewport = w.viewport_size();
    let side = (viewport.height - px(245.))
        .min(viewport.width - px(64.))
        .min(px(260.));
    (side >= px(120.)).then_some(side)
}
