use super::tab;
use crate::components::buttons;
use crate::tabs::drag::TabTarget;
use kade_client::workspace::directory_detail;

use crate::theme;
use gpui::prelude::*;
use gpui::{ElementId, FontWeight, Window, div, rgb};

#[derive(Clone)]
pub(super) struct TabTooltip(pub(super) TabTarget);

impl TabTooltip {
    pub(super) fn row_id(&self) -> ElementId {
        let host = ElementId::from(("workspace-tab", self.0.host.entity_id()));
        ElementId::from((host, self.0.id.to_string()))
    }
}

impl Render for TabTooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(host) = self.0.host.upgrade() else {
            return div();
        };
        let app = host.read(cx);

        let Some(row) = tab::listed(app)
            .into_iter()
            .find(|row| row.target == self.0.id)
        else {
            return div();
        };

        let ui = app.settings.ui();
        let field = |text: &str, lines| buttons::tooltip_field(window, text.to_owned(), lines);
        buttons::tooltip_rows(ui)
            .child(field(row.label, 3).font_weight(FontWeight::MEDIUM))
            .when_some(directory_detail(row.label, row.directory), |tip, path| {
                tip.child(field(path, 2).text_color(rgb(ui.muted)))
            })
            .when_some(tab::activity(app, &row, ui), |tip, (indicator, detail)| {
                let color = theme::readable_accent(indicator.color, ui.surface);
                tip.child(field(detail, 3).text_color(rgb(color)))
            })
    }
}
