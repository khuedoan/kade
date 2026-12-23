use super::{Cell, Focus, Header, Surface};
use crate::components::chrome;
use crate::resume::PanePreferences;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Div, ExternalPaths, MouseButton, Stateful, Window, div, px, rgb, transparent_black};

impl Cell {
    pub(super) fn header(
        &self,
        ui: Ui,
        title: Stateful<Div>,
        indicator: Option<chrome::ActivityIndicator>,
        color: Option<u32>,
    ) -> Stateful<Div> {
        let id = self.id;
        let layout = self.layout.title_layout;
        let band = color
            .or_else(|| (self.layout.header == Header::OnHover).then_some(ui.surface))
            .map(|fill| chrome::PaneEdge::Top.background(fill, self.inner_radius(), self.joined));
        chrome::pane_header(
            ui,
            title,
            self.selected(),
            indicator,
            PanePreferences::PADDING,
            band,
        )
        .id(("pane-header", id.get()))
        .debug_selector(|| format!("pane-header-{id}"))
        .h(px(layout.height))
        .pt(px(layout.height - chrome::PANE_HEADER_HEIGHT))
        .pl(px(layout.left))
        .pr(px(layout.right))
    }
}
