use super::{Cell, Frame};
use crate::blocks::preview::FilePane;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Role, Stateful, Window};

impl Cell {
    pub(super) fn file(
        &self,
        app: &Desktop,
        file: &FilePane,
        frame: &mut Frame,
        window: &Window,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let id = self.id;
        let ui = app.settings.ui();
        let tile = self
            .container(app, ui)
            .id(("file-tile", id.get()))
            .debug_selector(|| format!("file-tile-{id}"))
            .role(Role::Group)
            .aria_label(format!("File pane {}", file.label()));
        let body = file
            .body(id, app, frame, cx)
            .debug_selector(|| format!("file-body-{id}"));

        self.with_header(
            app,
            tile,
            body,
            || self.title(app, ui.canvas, None, window, cx),
            cx,
        )
    }
}
