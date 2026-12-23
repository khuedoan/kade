//! Retain the terminal body while its inputs match. Paint cursor effects and
//! marked text over the live viewport.

use super::input::TextInput;
use crate::blocks::terminal;
use crate::components::{
    Cursor, CursorDecoration, Metrics, PaneBackground, PaneCursor, PaneStyle, Viewport,
};
#[cfg(feature = "scene")]
use crate::scene::Paints;
use crate::theme::Ui;
use gpui::prelude::*;
#[cfg(feature = "scene")]
use kade_client::PaneId;
use kade_config::theme::{CursorEffect, CursorEffectMotion};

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
