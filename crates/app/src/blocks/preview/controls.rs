use super::pdf::PageChange;
use super::{FileDrag, FilePane, FileView};
use crate::actions::{Command, PaletteItems, matches_query};
use crate::components::buttons;
use crate::components::chrome::Pressable as _;
use crate::theme::Ui;
use crate::window::Desktop;
use crate::workspace::grid::Frame;
use gpui::prelude::*;
use gpui::{App, Context, Div, EntityId, Keystroke, Role, Stateful, div, px, rgb};
use kade_client::PaneId;
use kade_preview::navigation::{Selection, Step};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Action {
    Close,
    OpenPane,
    Save,
    Open,
    File(Step),
    Page(Step),
}

impl Action {
    fn enabled(self, app: &Desktop, selected: &Selection<FileView>, cx: &App) -> bool {
        let view = selected.view.read(cx);
        match self {
            Self::Close => true,
            Self::OpenPane => app.workspace.layout().focused().is_some(),
            Self::Page(step) => view
                .pdf()
                .and_then(|pdf| pdf.destination(PageChange::By(step)))
                .is_some(),
            Self::Open | Self::Save | Self::File(_) if !app.workspace.view().native_io() => false,
            Self::Open => view.can_open(),
            Self::Save => view.bytes().is_some() || app.workspace.host().is_remote(),
            Self::File(step) => selected.can_step(step),
        }
    }

    fn button(self, ui: Ui) -> Stateful<Div> {
        let button = |id, icon, label| buttons::toolbar_button(ui, id, icon, label);

        match self {
            Self::OpenPane => button("open-preview-pane", "columns-2", "Open in pane"),
            Self::Close => button("close-preview", "x", "Close preview · Esc"),
            Self::Save => {
                let label = if cfg!(target_os = "macos") {
                    "Save a copy · ⌘S"
                } else {
                    "Save a copy · Ctrl+S"
                };
                button("save-preview", "download", label)
            }
            Self::Open => {
                let label = if cfg!(target_os = "macos") {
                    "Open in system viewer · ⌘O"
                } else {
                    "Open in system viewer · Ctrl+O"
                };
                button("open-preview", "external-link", label)
            }

            Self::File(Step::Previous) => {
                button("previous-preview", "chevron-left", "Previous file · ←")
            }
            Self::File(Step::Next) => button("next-preview", "chevron-right", "Next file · →"),
            Self::Page(Step::Previous) => {
                button("previous-pdf-page", "chevron-up", "Previous page · ↑")
            }
            Self::Page(Step::Next) => button("next-pdf-page", "chevron-down", "Next page · ↓"),
        }
    }
}

#[derive(Clone, Copy)]
enum Surface {
    Preview,
    Pane(PaneId),
}

impl Surface {
    fn selection(self, app: &Desktop) -> Option<&Selection<FileView>> {
        match self {
            Self::Preview => app.previews.preview.as_ref(),
            Self::Pane(id) => app.workspace.file_block(id).map(FilePane::selected),
        }
    }
}

impl Desktop {
    pub(crate) fn file_pane_items(&self, items: &mut PaletteItems<'_>, query: &str, cx: &App) {
        let Some(id) = self.workspace.layout().focused() else {
            return;
        };
        let Some(file) = self.workspace.file_block(id) else {
            return;
        };
        let selected = file.selected();
        for (action, label) in [
            (Action::File(Step::Previous), "Previous file"),
            (Action::File(Step::Next), "Next file"),
            (Action::Open, "Open in system viewer"),
            (Action::Save, "Save a copy"),
        ] {
            if matches_query(query, [label]) && action.enabled(self, selected, cx) {
                items.push((
                    Command::FilePaneAction(id, selected.view.id(), action),
                    label,
                    "",
                ));
            }
        }
    }

    pub(crate) fn run_file_pane_action(
        &mut self,
        pane: PaneId,
        view: EntityId,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        self.file_action(Surface::Pane(pane), view, action, cx);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn copy_file_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.workspace.view().native_io()
            && let Some(selected) = Surface::Pane(id).selection(self)
            && let Some(file) = FileDrag::selected(self, selected, cx)
        {
            self.copy_document(file, cx);
        }
    }

    pub(crate) fn preview_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        self.file_key(Surface::Preview, key, cx);
    }

    pub(crate) fn file_pane_key(&mut self, id: PaneId, key: &Keystroke, cx: &mut Context<Self>) {
        self.file_key(Surface::Pane(id), key, cx);
    }

    fn file_key(&mut self, surface: Surface, key: &Keystroke, cx: &mut Context<Self>) {
        let Some(selected) = surface.selection(self) else {
            return;
        };
        let shortcut = key.modifiers.platform || key.modifiers.control;

        #[cfg(target_os = "macos")]
        if key.modifiers.platform
            && key.key == "c"
            && self.workspace.view().native_io()
            && let Some(file) = FileDrag::selected(self, selected, cx)
        {
            self.copy_document(file, cx);
            return;
        }
        let action = match key.key.as_str() {
            "space" | "escape" if matches!(surface, Surface::Preview) => Action::Close,
            "enter" if matches!(surface, Surface::Preview) => Action::Save,
            "s" if shortcut => Action::Save,
            "o" if shortcut => Action::Open,
            "left" if !key.modifiers.shift => Action::File(Step::Previous),
            "right" if !key.modifiers.shift => Action::File(Step::Next),
            _ => return selected.view.key(key, cx),
        };
        self.file_action(surface, selected.view.id(), action, cx);
    }

    fn file_action(
        &mut self,
        surface: Surface,
        id: EntityId,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = surface
            .selection(self)
            .filter(|file| file.view.id() == id && action.enabled(self, file, cx))
        else {
            return;
        };

        match action {
            Action::Close => {
                self.previews.preview = None;
            }
            Action::OpenPane => {
                if let Some(file) = self.previews.preview.take() {
                    self.open_file_pane(file, cx);
                }
            }
            Action::Open => return selected.view.open(cx),
            Action::Save => {
                self.workspace.save_document(selected, cx);
                if matches!(surface, Surface::Preview) {
                    self.previews.preview = None;
                }
            }
            Action::File(step) => match surface {
                Surface::Preview => {
                    if let Some(selection) = self.previews.preview.as_mut() {
                        selection.step(step, |path| {
                            FileView::load(self.workspace.host().clone(), path, cx)
                        });
                    }
                }
                Surface::Pane(pane) => {
                    self.workspace.step_file_pane(pane, step, cx);
                    self.publish_files(self.workspace.tabs().current().id, cx);
                }
            },
            Action::Page(step) => return selected.view.turn(step, cx),
        }
        cx.notify();
    }

    pub(crate) fn file_view(&mut self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let selected = self.previews.preview.as_ref()?;
        let view = selected.view.read(cx);
        let mut frame = self.grid.pane_clock.frame(false);
        let content = view.present(&mut frame);
        self.grid.schedule_preview(&frame, cx);

        let ui = self.settings.ui();
        let controls = Controls {
            surface: Surface::Preview,
            selected,
            app: self,
            cx,
        };
        let button = |action| controls.button(action);
        let actions = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            .child(button(Action::OpenPane))
            .child(button(Action::Open))
            .child(button(Action::Save))
            .child(div().mx(px(5.)).w(px(1.)).h(px(16.)).bg(rgb(ui.edge)))
            .child(button(Action::Close));

        Some(content.render(
            ui,
            selected.path(),
            controls.navigation(),
            actions,
            view.scroll(),
            controls.footer(),
        ))
    }
}

struct Controls<'a, 'view> {
    surface: Surface,
    selected: &'a Selection<FileView>,
    app: &'a Desktop,
    cx: &'a Context<'view, Desktop>,
}

impl Controls<'_, '_> {
    fn button(&self, action: Action) -> Stateful<Div> {
        let selected = self.selected;
        let id = selected.view.id();
        let surface = self.surface;
        let button = action.button(self.app.settings.ui());
        if !action.enabled(self.app, selected, self.cx) {
            return button.opacity(0.32).cursor_default();
        }
        let activate = self.cx.listener(move |app, _, _, cx| {
            app.file_action(surface, id, action, cx);
        });
        let drag = match action {
            Action::Save => FileDrag::selected(self.app, selected, self.cx),
            _ => None,
        };
        button
            .on_press_unless(drag.is_some(), activate)
            .when_some(drag, |button, file| {
                file.attach(button, self.app.settings.ui(), self.cx)
            })
    }

    fn navigation(&self) -> Option<Div> {
        (self.selected.position().count > 1).then(|| {
            div()
                .flex()
                .flex_shrink_0()
                .child(self.button(Action::File(Step::Previous)))
                .child(self.button(Action::File(Step::Next)))
        })
    }

    fn footer(&self) -> Option<Div> {
        let view = self.selected.view.read(self.cx);
        let ui = self.app.settings.ui();
        let button = |action| self.button(action);
        let error = view.viewer_error().map(str::to_owned);

        let pages = view.pdf().filter(|pdf| pdf.count() > 1).map(|pdf| {
            let page = pdf.page();
            let count = pdf.count();

            div()
                .flex()
                .gap_2()
                .items_center()
                .child(button(Action::Page(Step::Previous)))
                .child(
                    div()
                        .id("pdf-page")
                        .role(Role::Label)
                        .aria_label(format!("Page {page} of {count}"))
                        .child(format!("{page} / {count}")),
                )
                .child(button(Action::Page(Step::Next)))
        });

        (error.is_some() || pages.is_some()).then(|| {
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .items_center()
                .px_3()
                .pb_2()
                .text_xs()
                .text_color(rgb(ui.muted))
                .children(error)
                .children(pages)
        })
    }
}

impl FilePane {
    pub(crate) fn body(
        &self,
        id: PaneId,
        app: &Desktop,
        frame: &mut Frame,
        cx: &Context<Desktop>,
    ) -> Div {
        let view = self.selected().view.read(cx);
        let controls = Controls {
            surface: Surface::Pane(id),
            selected: self.selected(),
            app,
            cx,
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(
                view.present(frame)
                    .body(app.settings.ui(), self.label(), view.scroll()),
            )
            .children(controls.footer())
    }
}
