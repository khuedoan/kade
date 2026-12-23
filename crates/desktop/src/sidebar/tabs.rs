mod cache;
mod controls;
mod filter;
mod host;
mod minimap;
mod rows;
mod sections;
mod session;
mod tab;
mod tooltip;

use self::filter::Search;
use crate::components::buttons::Tool;
use crate::components::chrome::metrics;
use crate::components::{buttons, chrome};
use crate::layout;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Window, div, px, rgb};

impl Desktop {
    pub(crate) fn tab_sidebar(
        &mut self,
        width: i32,
        toolbar: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = chrome::sidebar_colors(self.settings.ui());
        let sidebar = chrome::tab_sidebar(ui, width).child(toolbar.bg(rgb(ui.chrome)));
        let scroll = self
            .machines
            .host_state(cx)
            .and_then(|hosts| hosts.activity_scroll.clone());

        let (sidebar, search) = if let Some(scroll) = scroll {
            let list = self.activity_sidebar(ui, &scroll, window, cx);
            (sidebar.child(list), Search::Activity)
        } else {
            let tabs = sidebar.child(cache::list(self, ui, window, cx));
            (tabs, Search::Tabs)
        };

        sidebar.child(footer(self, search, layout::logical_pixels(width), ui, cx))
    }
}

fn footer(app: &Desktop, search: Search, width: f32, ui: Ui, cx: &Context<Desktop>) -> Div {
    let footer = div().flex().items_center().flex_shrink_0();

    let session = if app.workspace.catalog().connected() {
        Tool::NewSession
    } else {
        Tool::Sessions
    };

    footer
        .pl(px(metrics::TEXT_INSET))
        .pr(px(metrics::BUTTON_INSET))
        .gap(px(metrics::SIDEBAR_GAP))
        .h(px(2. * metrics::HEADER_CENTER))
        .child(filter::control(
            app,
            search,
            filter::Width::for_footer(width),
            ui,
            cx,
        ))
        .child(
            buttons::sidebar_group()
                .child(app.tool_button(ui, session, cx))
                .child(app.tool_button(ui, Tool::Connect, cx)),
        )
}
