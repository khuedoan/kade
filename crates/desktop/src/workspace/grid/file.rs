use super::header::LABEL_WITH_ICON;
use super::{Cell, Frame};
use crate::actions::Command;
use crate::blocks::preview::FilePane;
use crate::components::chrome::{Pressable as _, metrics};
use crate::components::{buttons, chrome};
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, Role, SharedString, Stateful, div, px};
use kade_config::commands::Builtin;

impl Cell {
    pub(super) fn file(
        &self,
        app: &Desktop,
        file: &FilePane,
        frame: &mut Frame,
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
            .body(id, app, self.width(), frame, cx)
            .debug_selector(|| format!("file-body-{id}"));

        self.with_header(app, tile, body, || self.file_title(app, file, cx), cx)
    }

    fn file_title(&self, app: &Desktop, file: &FilePane, cx: &Context<Desktop>) -> Stateful<Div> {
        let id = self.id;
        let ui = app.settings.ui();
        let name: SharedString = file.label().to_owned().into();
        let width = self.layout.title_layout.width;
        let icon = (width >= LABEL_WITH_ICON).then(|| {
            let color = if self.selected() { ui.title } else { ui.muted };
            buttons::icon("document", metrics::ICON, color)
                .flex_shrink_0()
                .into_any_element()
        });
        let title = chrome::pane_title(ui, name.clone(), file.folder(), icon)
            .id(("file-title", id.get()))
            .debug_selector(|| format!("file-title-{id}"))
            .flex_grow_1()
            .cursor_move()
            .role(Role::Group)
            .aria_label(format!("Drag pane {name}"))
            .tooltip(buttons::tooltip(
                file.selected().path().to_string().into(),
                ui,
            ));
        let title = app.workspace.draggable_pane(ui, title, id, name, cx);

        let zoomed = app.workspace.layout().zoomed();
        let zoom = if zoomed {
            ("minimize-2", "Restore file pane")
        } else {
            ("maximize-2", "Zoom file pane")
        };
        let zoom_button = buttons::pane_button(ui, "zoom-file-pane", zoom.0, zoom.1)
            .size(px(metrics::PANE_BUTTON))
            .on_press(cx.listener(move |app, _, w, cx| {
                app.focus_id(id, cx);
                if app.workspace.focused_display_pane() == Some(id) {
                    app.run(&Command::from(Builtin::ZoomOrRestorePane), w, cx);
                }
            }));
        let close = buttons::pane_button(ui, "close-file-pane", "x", "Close file pane")
            .size(px(metrics::PANE_BUTTON))
            .on_press(cx.listener(move |app, _, _, cx| app.close_file_pane(id, cx)));

        self.header(ui, title, None, None).child(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .when(width >= 3. * metrics::PANE_BUTTON, |row| {
                    row.child(zoom_button)
                })
                .child(close),
        )
    }
}
