use super::header::{LABEL_WIDTH, LABEL_WITH_ICON};
use super::{Cell, Focus, Header, Surface};
use crate::components::buttons::Tool;
use crate::theme::{self, Ui};
use gpui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Actions {
    layer: Option<Tool>,
    zoom: Option<Tool>,
}

struct ActionSlots {
    leading: [Option<Tool>; 4],
    close: Option<Tool>,
}
