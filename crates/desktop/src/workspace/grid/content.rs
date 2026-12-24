mod image;
mod input;

use self::input::TextInput;
use super::{Cell, Focus, Frame, Surface};
use crate::blocks::terminal;
use crate::blocks::terminal::pane::Pane;
use crate::components::navigation::PaneBounds;
use crate::components::{Metrics, PaneBackground, PaneCursor};
use crate::layout::{self, Tile};
use crate::resume::PanePreferences;
use crate::theme::Ui;
use crate::window::{Desktop, pointer};
use gpui::prelude::*;
use gpui::{Div, Size, div, px, rgb};
use kade_config::Workspace;
use kade_config::theme::{CursorEffect, CursorEffectMotion};
use kade_protocol::terminal::Input;
use std::rc::Rc;

impl Pane {
    pub(super) fn fit_terminal(&mut self, tile: Tile, metrics: &Metrics, viewport: &Viewport) {
        self.terminal_insets = viewport.insets;
        let size = viewport.content_size(tile);

        if let Some(terminal) = &mut self.terminal
            && let Ok(Some(size)) = terminal.resize(size.width, size.height, metrics)
            && let Some(tx) = &mut self.tx
            && tx.try_send(Input::Fit(terminal.geometry(size))).is_ok()
        {
            terminal.mark_size_queued(size);
        }
    }
}

pub(super) struct Viewport {
    insets: Size<f32>,
    padding_x: f32,
    top_padding: f32,
    bottom_padding: f32,
}

fn column_padding(requested: f32, room: f32) -> f32 {
    if room >= 2. * requested {
        return requested;
    }

    (room / 2.).floor().max(0.)
}

fn row_padding(top: f32, bottom: f32, room: f32) -> (f32, f32) {
    if room >= top + bottom {
        return (top, bottom);
    }

    let room = room.max(0.);
    let above = (room / 2.).floor().min(top).max(room - bottom);
    (above, room - above)
}

impl Viewport {
    pub(super) fn content_size(&self, tile: Tile) -> Size<f32> {
        gpui::size(
            layout::logical_pixels(tile.width) - self.insets.width,
            layout::logical_pixels(tile.height) - self.insets.height,
        )
    }

    pub(super) fn new(
        app: &Desktop,
        tile: Tile,
        rect: PaneBounds,
        surface: Surface,
        title_height: f32,
    ) -> Self {
        let terminal = &app.settings.config.terminal;
        let padding = PanePreferences::PADDING;
        let has_header = title_height > 0.;
        let border = surface.border();

        let inset = app
            .workspace
            .panes
            .get(&tile.id)
            .and_then(|pane| pane.screen()?.program_padding());
        let padding_x = inset.or(terminal.padding_x).unwrap_or(padding);
        let padding_y = inset.or(terminal.padding_y);
        let top_padding = padding_y.unwrap_or(if has_header && !app.settings.pane_style.compact {
            5.
        } else {
            padding
        });
        let bottom_padding = if surface == Surface::Floating {
            top_padding
        } else {
            padding_y.unwrap_or(padding)
        };

        let metrics = &app.settings.terminal_metrics;
        let borders = 2. * border;
        let horizontal = layout::logical_pixels(rect.width()) - borders - metrics.cell_width;
        let vertical =
            layout::logical_pixels(rect.height()) - borders - title_height - metrics.line_height;
        let padding_x = column_padding(padding_x, horizontal);
        let (top_padding, bottom_padding) = row_padding(top_padding, bottom_padding, vertical);

        let sides = 2. * (padding_x + border);
        let insets = gpui::size(
            layout::logical_pixels(tile.width - rect.width().max(1)) + sides,
            layout::logical_pixels(tile.height - rect.height().max(1))
                + title_height
                + top_padding
                + bottom_padding
                + borders,
        );

        Self {
            insets,
            padding_x,
            top_padding,
            bottom_padding,
        }
    }

    fn element(self) -> Div {
        div()
            .size_full()
            .px(px(self.padding_x))
            .pt(px(self.top_padding))
            .pb(px(self.bottom_padding))
            .overflow_hidden()
    }
}

impl Cell {
    fn appearance(
        &self,
        mut ui: Ui,
        settings: &Workspace,
        frame: &terminal::Frame,
    ) -> (Ui, PaneBackground, f32) {
        let canvas = match frame.visible_screen() {
            Some(screen) if self.layout.surface == Surface::Floating => {
                ui.canvas = screen.margin_background();
                ui.canvas
            }
            Some(screen) => screen.background,
            None => ui.canvas,
        };

        if self.focus != Focus::Dimmed {
            return (ui, PaneBackground::Opaque, 1.);
        }

        match (
            settings.inactive_background_opacity,
            settings.inactive_content_opacity,
        ) {
            (None, None) => (ui, PaneBackground::Dimmed, 1.),
            (background, content) => {
                let background = rgb(canvas).opacity(background.unwrap_or(1.));
                ui.canvas = u32::from(rgb(ui.chrome).blend(background)) >> 8;
                (ui, PaneBackground::Transparent, content.unwrap_or(1.))
            }
        }
    }

    fn pointer_target(&self) -> pointer::HitTarget {
        pointer::HitTarget {
            id: self.id,
            draggable: self.drag_handle,
            floating: self.layout.surface == Surface::Floating,
        }
    }

    pub(super) fn content(
        &self,
        app: &mut Desktop,
        tile: Tile,
        frame: &mut Frame,
        cx: &Context<Desktop>,
    ) -> (Div, Ui) {
        let id = self.id;
        #[cfg(feature = "scene")]
        let paints = app.workspace.surface_paints();
        let ui = app.settings.ui();
        let settings = &app.settings.config.workspace;
        let metrics = app.settings.terminal_metrics.clone();
        let effect = app.settings.config.terminal.cursor_effect;
        let motion = if cx.reduce_motion() {
            CursorEffectMotion::Static
        } else {
            app.settings.config.terminal.cursor_effect_motion
        };
        let editing = app.input.composition(id).is_none() && app.input.keyboard.copy_mode.is_none();

        let viewport = self.layout.viewport(app, tile);
        let text_input = TextInput::for_pane(app, id, cx);

        let pane = app
            .workspace
            .panes
            .get_mut(&id)
            .expect("layout refers to an open pane");
        frame.wake_after(pane.connection_delay());

        pane.minimum_title_width = self.layout.title_layout.minimum_width;

        let retained = app.grid.layout_frame.is_some();
        if !retained {
            pane.fit_terminal(tile, &metrics, &viewport);
        }
        let Some(terminal) = &mut pane.terminal else {
            return (viewport.element(), ui);
        };
        let presented = if retained {
            frame.wake_after(terminal.render_delay());
            terminal.last_frame()
        } else {
            frame.terminal(terminal).unwrap_or_default()
        };

        let viewport = viewport.element();
        let (pane_ui, background, content_opacity) = self.appearance(ui, settings, &presented);

        let selected = self.selected();
        let blink = text_input.as_ref().is_some_and(TextInput::can_blink);
        let scroll_offset = presented.scroll_offset;
        let cell = presented.screen.paint_cursor(scroll_offset > 0.);
        let blink_visible = frame.cursor_visible(&mut pane.blink, cell.filter(|_| blink));
        let cursor =
            if !blink_visible || pane.status.is_closed() || (selected && text_input.is_none()) {
                None
            } else if selected && frame.window_active {
                cell.map(|cursor| PaneCursor::Active(cursor.style))
            } else {
                Some(PaneCursor::Outline)
            };

        let effect = (effect != CursorEffect::Off
            && matches!(cursor, Some(PaneCursor::Active(_)))
            && cell.is_some_and(|cell| cell.visible && !cell.password_input)
            && editing
            && !retained
            && scroll_offset <= 0.
            && !terminal.has_selection()
            && terminal
                .scroll_position()
                .is_ok_and(|(top, bottom)| top == bottom))
        .then_some(image::Effect {
            choice: effect,
            motion,
            now_ms: frame.now_ms(),
        });
        let bounds = Rc::clone(&pane.terminal_bounds);
        let interactive = !retained && terminal.accepts_pointer();
        let scrollbar = interactive
            .then(|| self.scrollbar(app, frame, cx))
            .flatten();

        let view = pointer::mouse_events(
            viewport.relative().opacity(content_opacity),
            self.pointer_target(),
            Rc::clone(&bounds),
            cx,
        )
        .child(
            image::Body {
                presented,
                ui: pane_ui,
                background,
                cursor,
                effect,
                metrics,
                #[cfg(feature = "scene")]
                pane: id,
                #[cfg(feature = "scene")]
                paints,
            }
            .element(bounds, interactive, text_input, cell),
        )
        .children(scrollbar);

        (view, pane_ui)
    }
}

#[cfg(test)]
mod tests {
    use super::{column_padding, row_padding};

    #[test]
    fn a_narrow_pane_gives_padding_back_to_the_last_column() {
        let inside = 220. - 2.;
        assert_eq!(column_padding(120., inside - 8.5), 104.);
        assert_eq!(column_padding(5.5, 11.), 5.5);

        for (cell, requested) in [(5., 0.), (5., 5.5), (8.5, 8.), (8.5, 12.), (24., 120.)] {
            for width in 0_u16..=280 {
                let room = f32::from(width) - cell;
                let padding = column_padding(requested, room);

                assert!((0.0..=requested).contains(&padding));
                assert!(2. * padding <= room.max(0.));
                if 2. * requested <= room {
                    assert_eq!(padding, requested);
                }
            }
        }
    }

    #[test]
    fn a_short_pane_gives_padding_back_to_the_last_row() {
        assert_eq!(row_padding(5., 5., 2.), (1., 1.));
        assert_eq!(row_padding(5., 8., 12.), (5., 7.));
        assert_eq!(row_padding(5., 8., 13.), (5., 8.));
        assert_eq!(row_padding(5., 8., -1.), (0., 0.));

        for height in 0_u16..140 {
            let available = f32::from(height);
            for (top, bottom) in [(5., 8.), (8., 8.), (0., 0.), (64., 64.)] {
                let (a, b) = row_padding(top, bottom, available);
                assert!((0.0..=top).contains(&a) && (0.0..=bottom).contains(&b));
                assert_eq!(a + b, available.min(top + bottom));
            }
        }
    }
}
