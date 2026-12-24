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

fn selector_status(message: &str, color: u32) -> gpui::Stateful<Div> {
    caption(message.to_owned(), color)
        .id("picker-status")
        .role(Role::Status)
        .aria_label(message.to_owned())
}

fn caption(text: String, color: u32) -> Div {
    div()
        .px_3()
        .py_2()
        .text_sm()
        .text_color(rgb(color))
        .child(text)
}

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
    pub(super) fn new(palette: &Palette, pick: Option<&Pick>) -> Self {
        let kind = match &palette.page {
            Page::Sessions(_) => RowKind::Session,
            Page::Commands(_)
            | Page::PaneActions(_)
            | Page::SidebarActions { .. }
            | Page::TabActions { .. } => RowKind::Action,
            Page::Devices(_)
            | Page::Activity
            | Page::Hosts(HostAction::Forget, _)
            | Page::PortForwards(None)
            | Page::SessionForwards(_)
            | Page::Services { .. } => RowKind::Stacked,
            _ if pick.is_some_and(has_subtitle) => RowKind::Stacked,
            _ => RowKind::Inline,
        };
        Self {
            kind,
            anchored: palette.anchor().is_some(),
            extra_height: if pick.is_some() { 94. } else { 0. },
        }
    }

    pub(super) fn page_size(self, w: &Window) -> usize {
        let available = f32::from(w.viewport_size().height) - 137. - self.extra_height;
        navigation::slots(available, self.height()).clamp(1, 9)
    }

    pub(super) const fn height(self) -> f32 {
        match (self.anchored, self.kind) {
            (true, _) => 28.,
            (false, RowKind::Stacked) => 50.,
            (false, _) => 34.,
        }
    }
}

fn has_subtitle(pick: &Pick) -> bool {
    pick.items.iter().any(|item| {
        matches!(
            item,
            Choice::Item {
                subtitle: Some(_),
                ..
            }
        )
    })
}

struct MenuSize {
    width: Pixels,
    height: Pixels,
    rows: PickerRows,
}

impl MenuSize {
    fn new(palette: &Palette, w: &Window, pick: Option<&Pick>, count: usize) -> Self {
        let rows = PickerRows::new(palette, pick);

        let width = match (rows.anchored, rows.kind) {
            (true, _) if matches!(palette.page, Page::SidebarOptions { .. }) => 200.,
            (true, _) => 238.,
            (false, _) if matches!(palette.page, Page::Entry(_)) => 330.,
            (false, _)
                if matches!(
                    palette.page,
                    Page::Hosts(HostAction::Open, _)
                        | Page::Devices(_)
                        | Page::Answer(Confirmation::Revoke(_))
                ) =>
            {
                610.
            }
            (false, _) if palette.machine_form() => 386.,
            (false, RowKind::Stacked) => 520.,
            (false, _) => 478.,
        };
        Self {
            width: (w.viewport_size().width - px(24.)).clamp(px(1.), px(width)),
            height: px(rows.height()) * rows.page_size(w).min(count),
            rows,
        }
    }
}

fn qr_size(w: &Window) -> Option<Pixels> {
    let viewport = w.viewport_size();
    let side = (viewport.height - px(245.))
        .min(viewport.width - px(64.))
        .min(px(260.));
    (side >= px(120.)).then_some(side)
}
