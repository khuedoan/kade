use super::controls::{self, ROW_BUTTON};
use super::sections::Disclosure;
use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, FontWeight, Role, SharedString, Stateful, WeakEntity, div, px, rgb};

struct DraggedHost(HostViewId);

#[derive(PartialEq)]
pub(super) struct Header {
    pub(super) view: WeakEntity<Desktop>,
    pub(super) ui: Ui,
    pub(super) icons: bool,
    pub(super) name: String,
    icon: &'static str,
    disclosure: Option<Disclosure>,
    can_reorder: bool,
}
