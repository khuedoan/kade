//! Retain the terminal body while its inputs match. Paint cursor effects and
//! marked text over the live viewport.

use super::input::TextInput;
use crate::blocks::terminal;
use crate::components;
#[cfg(feature = "visual-tests")]
use crate::components::TextLayers;
use crate::components::{
    Cursor, CursorDecoration, Metrics, PaneBackground, PaneCursor, PaneStyle, Viewport,
};
#[cfg(feature = "scene")]
use crate::scene::Paints;
use crate::theme::Ui;
use crate::window::render::cache;
use gpui::prelude::*;
use gpui::{App, Bounds, Pixels, Window, canvas, px, size};
#[cfg(feature = "scene")]
use kade_client::PaneId;
use kade_config::theme::{CursorEffect, CursorEffectMotion};
use kade_terminal::ViewportCursor;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

pub(super) struct Effect {
    pub(super) choice: CursorEffect,
    pub(super) motion: CursorEffectMotion,
    pub(super) now_ms: u64,
}

pub(super) struct Body {
    pub(super) presented: terminal::Frame,
    pub(super) ui: Ui,
    pub(super) background: PaneBackground,
    pub(super) cursor: Option<PaneCursor>,
    pub(super) effect: Option<Effect>,
    pub(super) metrics: Metrics,
    #[cfg(feature = "scene")]
    pub(super) pane: PaneId,
    #[cfg(feature = "scene")]
    pub(super) paints: Option<Paints>,
}

impl Body {
    pub(super) fn element(
        self,
        hitbox: Rc<Cell<Option<Bounds<Pixels>>>>,
        interactive: bool,
        text_input: Option<TextInput>,
        cell: Option<ViewportCursor>,
    ) -> impl IntoElement {
        let grid = self.presented.grid_pixels(&self.metrics);
        let scroll_offset = self.presented.scroll_offset;
        let screen = self.presented.screen;
        let metrics = self.metrics;

        canvas(
            move |canvas, window, cx| {
                let bounds = Bounds::new(
                    canvas.origin,
                    size(
                        canvas.size.width.min(grid.width),
                        canvas.size.height.min(grid.height),
                    ),
                );
                hitbox.set(interactive.then_some(bounds));

                let decoration = self.effect.and_then(|effect| {
                    let cursor =
                        Cursor::locate(&screen, bounds.origin, self.cursor?, &metrics, false)?;
                    let cell_size = size(px(metrics.cell_width), px(metrics.line_height));
                    let decoration = CursorDecoration::prepare(
                        cursor,
                        effect.choice,
                        effect.motion,
                        bounds,
                        cell_size,
                        effect.now_ms,
                        window,
                    )?;
                    Some((decoration, Arc::clone(&screen), metrics.clone()))
                });
                let style = PaneStyle {
                    cursor: self.cursor.filter(|_| decoration.is_none()),
                    scroll_offset,
                    background: self.background,
                    trailing_width: canvas.size.width - bounds.size.width,
                    ..PaneStyle::default()
                };
                let capture = |window: &mut Window| Viewport::capture(screen, window);
                #[cfg(feature = "visual-tests")]
                let viewport = Paints::with_rows(self.paints.as_ref(), window, capture);
                #[cfg(not(feature = "visual-tests"))]
                let viewport = capture(window);

                let image = Image {
                    viewport,
                    ui: self.ui,
                    style,
                    metrics,
                    scale_bits: window.scale_factor().to_bits(),
                    #[cfg(feature = "scene")]
                    pane: self.pane,
                    #[cfg(feature = "scene")]
                    paints: self.paints,
                };

                (
                    bounds,
                    cache::prepare(image, bounds, window, cx),
                    decoration,
                )
            },
            move |_, (bounds, mut body, decoration), window, cx| {
                body.paint(window, cx);
                if let Some((decoration, screen, metrics)) = decoration {
                    decoration.paint(&screen, &metrics, window, cx);
                }
                if let Some(input) = text_input {
                    input.paint(cell, bounds, scroll_offset, window, cx);
                }
            },
        )
        .size_full()
    }
}

#[derive(PartialEq)]
struct Image {
    viewport: Viewport,
    ui: Ui,
    style: PaneStyle,
    metrics: Metrics,
    // GPUI compares bounds, clip, opacity and text style. A display switch
    // can change the device scale without changing any of these.
    scale_bits: u32,
    #[cfg(feature = "scene")]
    pane: PaneId,
    #[cfg(feature = "scene")]
    paints: Option<Paints>,
}

impl cache::Image for Image {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let style = self.style;
        #[cfg(feature = "visual-tests")]
        let style = if self.paints.as_ref().is_some_and(Paints::is_reference) {
            PaneStyle {
                text_layers: TextLayers::PerSpan,
                ..style
            }
        } else {
            style
        };
        components::paint(
            self.ui,
            &self.viewport,
            bounds,
            style,
            &self.metrics,
            window,
            cx,
        );

        #[cfg(feature = "scene")]
        if let Some(paints) = &self.paints {
            paints.pane(self.pane);
        }
    }
}
