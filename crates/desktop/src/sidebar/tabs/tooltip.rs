use super::tab;
use crate::tabs::drag::TabTarget;
use gpui::prelude::*;

#[derive(Clone)]
pub(super) struct TabTooltip(pub(super) TabTarget);
