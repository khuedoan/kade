use crate::components::buttons;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{FontWeight, SharedString, WeakEntity, Window, div, rgb};
use kade_protocol::ProcessRef;

#[derive(Clone)]
pub(super) struct ActivityTooltip {
    pub(super) host: WeakEntity<Desktop>,
    pub(super) name: SharedString,
    pub(super) address: ProcessRef,
}

impl Render for ActivityTooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(host) = self.host.upgrade() else {
            return div();
        };

        let app = host.read(cx);
        let ui = app.settings.ui();

        let Some(row) = app
            .workspace
            .activity_for_host(&app.settings, ui, &self.host, &self.name)
            .into_iter()
            .find(|row| row.hint.address == self.address)
        else {
            return div();
        };

        let field = |text| buttons::tooltip_field(window, text, 4);
        buttons::tooltip_rows(ui)
            .child(field(row.title).font_weight(FontWeight::MEDIUM))
            .child(field(row.location).text_color(rgb(ui.muted)))
            .child(field(row.detail))
    }
}
