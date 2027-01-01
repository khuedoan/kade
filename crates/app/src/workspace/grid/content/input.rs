//! Keep marked text and the platform input handler live over a reused terminal.

use crate::blocks::terminal::ime::Handler;
use crate::components::{Metrics, ime};
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::{App, Bounds, ContentMask, Context, FocusHandle, Pixels, SharedString, Window, px};
use kade_client::PaneId;
use kade_terminal::ViewportCursor;
use std::ops::Range;

pub(super) struct TextInput {
    handler: Handler,
    focus: FocusHandle,
    ui: Ui,
    metrics: Metrics,
    preedit: Option<(SharedString, Range<usize>)>,
}

impl TextInput {
    pub(super) fn for_pane(app: &Desktop, pane: PaneId, cx: &Context<Desktop>) -> Option<Self> {
        app.accepts_composition(pane).then(|| Self {
            handler: Handler {
                app: cx.weak_entity(),
                pane,
                cursor: None,
            },
            focus: app.focus.clone(),
            ui: app.settings.ui(),
            metrics: app.settings.terminal_metrics.clone(),
            preedit: app
                .input
                .visible_composition(pane)
                .map(|state| (state.text.clone(), state.selected_bytes())),
        })
    }

    pub(super) const fn can_blink(&self) -> bool {
        self.preedit.is_none()
    }

    pub(super) fn paint(
        mut self,
        cell: Option<ViewportCursor>,
        mut bounds: Bounds<Pixels>,
        scroll_offset: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.handler.cursor = window.with_content_mask(Some(ContentMask { bounds }), |window| {
            bounds.origin.y -= px(scroll_offset);
            bounds.size.height += px(scroll_offset);
            ime::paint(
                self.ui,
                cell,
                self.preedit.as_ref(),
                bounds,
                &self.metrics,
                window,
                cx,
            )
        });
        window.handle_input(&self.focus, self.handler, cx);
    }
}
