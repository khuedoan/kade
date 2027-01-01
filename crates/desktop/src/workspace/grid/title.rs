use super::header::{LABEL_WIDTH, LABEL_WITH_ICON};
use super::{Cell, Focus, Header, Surface};
use crate::actions::{Command, Page, Palette};
use crate::blocks::Block;
use crate::components::buttons::Tool;
use crate::components::chrome::metrics;
use crate::components::{buttons, chrome};
use crate::layout::Layout;
use crate::theme::{self, Ui};
use crate::window::{Desktop, titlebar};
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{
    Div, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString, Stateful, Window, div, px,
};
use kade_client::workspace::directory_detail;
use kade_config::commands::Builtin;

#[derive(Clone, Copy)]
pub(super) struct Actions {
    layer: Option<Tool>,
    zoom: Option<Tool>,
}

struct ActionSlots {
    leading: [Option<Tool>; 4],
    close: Option<Tool>,
}

impl Actions {
    pub(super) fn new(layout: &Layout) -> Self {
        let splits = layout.has_splits();
        let layer = if layout.focused_is_floating() {
            Some(Tool::Dock)
        } else {
            splits.then_some(Tool::Float)
        };
        let zoom = if layout.zoomed() {
            Some(Tool::Restore)
        } else {
            splits.then_some(Tool::Zoom)
        };

        Self { layer, zoom }
    }

    fn slots(self, width: f32, focus: Focus) -> ActionSlots {
        let selected = focus.is_selected();

        let split = selected && width >= 220.;
        let close = selected && self.layer.is_some() && width >= 168.;

        ActionSlots {
            leading: [
                split.then_some(Tool::SplitRight),
                split.then_some(Tool::SplitDown),
                self.layer.filter(|_| selected && width >= 288.),
                self.zoom.filter(|_| selected && width >= 144.),
            ],
            close: close.then_some(Tool::ClosePane),
        }
    }
}

impl Cell {
    fn title_label(
        &self,
        workspace: &WorkspaceView,
        block: Block<'_>,
        ui: Ui,
        name: &SharedString,
    ) -> Div {
        let width = self.layout.title_layout.width;
        if width < LABEL_WIDTH {
            return div().h_full().min_w_0().flex_1();
        }

        let (icon, directory) = match block {
            Block::Terminal(pane, _) => (workspace.pane_icon(pane), workspace.pane_directory(pane)),
            Block::File(file) => ("document", file.folder()),
        };
        let icon = (width >= LABEL_WITH_ICON).then(|| {
            let color = if self.selected() { ui.title } else { ui.muted };
            div()
                .flex_shrink_0()
                .child(buttons::icon(icon, metrics::ICON, color))
                .into_any_element()
        });

        let detail = directory_detail(name, directory);
        chrome::pane_title(ui, name.clone(), detail, icon)
    }

    pub(super) fn title(
        &self,
        app: &Desktop,
        canvas: u32,
        inline_find: Option<Div>,
        window: &Window,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let id = self.id;
        let block = app.workspace.block(id);
        let pane = app.workspace.panes().get(&id);
        let color = pane
            .and_then(|pane| pane.screen())
            .and_then(|screen| screen.header_color());
        let base = app.settings.ui();

        let floating = self.layout.surface == Surface::Floating;
        let float_header =
            floating || (app.workspace.layout().zoomed() && app.workspace.layout().is_floating(id));
        let titlebar = self.titlebar;
        let background = color.or_else(|| (floating && canvas != base.canvas).then_some(canvas));
        let ui = background.map_or(base, |bg| theme::program_header(base, bg));

        let width = self.layout.title_layout.width;

        let name: SharedString =
            if app.workspace.host.is_remote() || app.other_hosts(cx).next().is_some() {
                format!("{} · {}", app.workspace.host_display_name(), block.label()).into()
            } else {
                block.label().to_owned().into()
            };
        let select = move |app: &mut Desktop,
                           event: &MouseDownEvent,
                           w: &mut Window,
                           cx: &mut Context<Desktop>| {
            if app.workspace.layout().focused() != Some(id) {
                app.focus_id(id, cx);
            }

            if float_header && event.click_count == 2 {
                app.run(&Command::from(Builtin::ZoomOrRestorePane), w, cx);
            }
            cx.stop_propagation();
        };

        let show_label = width >= LABEL_WIDTH;
        let title = self
            .title_label(&app.workspace, block, ui, &name)
            .when(!titlebar && !floating, Styled::flex_grow_1)
            .when(titlebar && self.drag_handle && width >= 144., |title| {
                title.pr(px(chrome::PANE_HEADER_HEIGHT / 2.))
            })
            .id(("pane-title", id.get()))
            .debug_selector(|| format!("pane-title-{id}"))
            .map(|title| match block {
                Block::File(file) => title.tooltip(buttons::tooltip(
                    file.selected().path().to_string().into(),
                    ui,
                )),
                Block::Terminal(..) => title,
            })
            .when(self.drag_handle, |title| {
                let title = title
                    .cursor_move()
                    .role(Role::Group)
                    .aria_label(format!("Drag pane {name}"))
                    .on_mouse_down(MouseButton::Left, cx.listener(select));
                app.workspace.draggable_pane(ui, title, id, name, cx)
            });

        let indicator = pane
            .and_then(|pane| {
                pane.indicator(
                    ui,
                    &app.settings.config.workspace,
                    app.workspace.marks(app.workspace.tabs.current().id).muted,
                )
            })
            .filter(|_| width >= metrics::PANE_BUTTON + metrics::ACTIVITY_DOT);
        self.header(ui, title, indicator, color)
            .when(!show_label, Styled::gap_0)
            .when(titlebar || float_header, |header| {
                header.when(floating, Styled::cursor_move).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                        if float_header && event.click_count == 2 {
                            select(app, event, w, cx);
                        } else if floating {
                            app.start_floating_drag(id, None, event, w, cx);
                        } else if titlebar {
                            titlebar::titlebar_press(event, w, cx);
                        }
                    }),
                )
            })
            .children(inline_find)
            .child(self.actions(app, ui, width, window, cx))
    }

    fn actions(
        &self,
        app: &Desktop,
        ui: Ui,
        width: f32,
        window: &Window,
        cx: &Context<Desktop>,
    ) -> Div {
        use crate::components::chrome::Pressable as _;

        let id = self.id;

        let controls = Ui {
            title: ui.muted,
            ..ui
        };
        let slots = self.title_actions.slots(width, self.focus);
        let leading = slots.leading.into_iter().flatten().filter(|&tool| {
            app.workspace.file_block(id).is_none()
                || app.can_run(&app.tool_details(tool, cx).action.into(), window)
        });

        let compact = |button: Stateful<Div>| {
            button
                .size(px(metrics::PANE_BUTTON))
                .flex_shrink_0()
                .opacity(0.7)
        };
        let button = |tool| {
            app.pane_action_button(controls, tool, window, cx)
                .map(compact)
        };

        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .children(leading.map(button))
            .child(
                buttons::pane_button(controls, "pane-menu", "ellipsis", "Pane actions")
                    .debug_selector(|| format!("pane-menu-{id}"))
                    .map(compact)
                    .on_press(
                        cx.listener(move |app, position: &Option<Point<Pixels>>, _, cx| {
                            app.overlay
                                .dismiss_palette(&mut app.workspace, &mut app.input);
                            if app.workspace.layout().focused() != Some(id) {
                                app.focus_id(id, cx);
                            }

                            app.overlay.open_palette(
                                &mut app.workspace,
                                &mut app.input,
                                Palette {
                                    page: Page::PaneActions(*position),
                                    ..Palette::default()
                                },
                            );
                            cx.notify();
                        }),
                    ),
            )
            .children(slots.close.map(button))
            .when(
                !self.selected() && self.layout.header == Header::Visible,
                |row| {
                    row.opacity(0.)
                        .group_hover("pane", |style| style.opacity(1.))
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Actions, Focus, Layout, Tool, metrics};

    const SELECTED: Focus = Focus::Selected { highlight: true };

    #[test]
    fn a_new_split_reserves_all_actions_in_their_final_order() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        layout.add(&mut pane_ids);
        let single = Actions::new(&layout).slots(400., SELECTED);
        assert!(single.close.is_none());

        let pane = layout.add(&mut pane_ids);
        let slots = Actions::new(&layout).slots(400., SELECTED);
        assert_eq!(
            slots.leading,
            [
                Some(Tool::SplitRight),
                Some(Tool::SplitDown),
                Some(Tool::Float),
                Some(Tool::Zoom)
            ]
        );
        assert_eq!(slots.close, Some(Tool::ClosePane));

        layout.toggle_floating(1120, 720);
        assert!(layout.is_floating(pane));
        let floating = Actions::new(&layout).slots(400., SELECTED);
        assert_eq!(floating.leading[2], Some(Tool::Dock));
        assert_eq!(floating.close, Some(Tool::ClosePane));
    }

    #[test]
    fn a_zoomed_terminal_keeps_its_file_split_controls() {
        use crate::workspace::grid::PaneViewport;

        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        let terminal = layout.add(&mut pane_ids);
        layout.add(&mut pane_ids);
        layout.focus_pane(terminal);
        layout.toggle_zoom();

        let viewport = PaneViewport {
            size: (1120, 720),
            ..PaneViewport::default()
        };
        let grid = viewport.grid(&layout, None);
        assert_eq!(grid.layers[0].tiles.len(), 1);
        let actions = grid.title_actions.slots(400., SELECTED);
        assert_eq!(actions.leading[2], Some(Tool::Float));
        assert_eq!(actions.leading[3], Some(Tool::Restore));
        assert_eq!(actions.close, Some(Tool::ClosePane));
    }

    #[test]
    fn zoomed_pane_offers_restore() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        layout.add(&mut pane_ids);
        layout.add(&mut pane_ids);

        layout.toggle_zoom();

        let restored = Actions::new(&layout).slots(400., SELECTED);
        assert_eq!(restored.leading[3], Some(Tool::Restore));
    }

    #[test]
    fn pane_actions_fit_and_leave_label_space_at_each_breakpoint() {
        let mut pane_ids = kade_client::PaneIds::new();
        let mut layout = Layout::new();
        layout.add(&mut pane_ids);
        layout.add(&mut pane_ids);

        for width in 24_u16..=480 {
            let width = f32::from(width);
            let slots = Actions::new(&layout).slots(width, SELECTED);
            assert_eq!(
                slots.leading[0],
                (width >= 220.).then_some(Tool::SplitRight)
            );
            assert_eq!(slots.leading[1], (width >= 220.).then_some(Tool::SplitDown));
            assert_eq!(slots.leading[2], (width >= 288.).then_some(Tool::Float));
            assert_eq!(slots.leading[3], (width >= 144.).then_some(Tool::Zoom));
            assert_eq!(slots.close, (width >= 168.).then_some(Tool::ClosePane));

            let count = 1
                + slots.leading.into_iter().flatten().count()
                + usize::from(slots.close.is_some());
            let span = f32::from(u8::try_from(count).unwrap()) * metrics::PANE_BUTTON;
            assert!(span <= width);
            if width >= 144. {
                assert!(width - span >= 96.);
            }

            for focus in [Focus::Normal, Focus::Dimmed] {
                let inactive = Actions::new(&layout).slots(width, focus);
                assert_eq!(inactive.leading, [None; 4]);
                assert!(inactive.close.is_none());
            }
        }
    }
}
