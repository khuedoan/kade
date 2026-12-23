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
