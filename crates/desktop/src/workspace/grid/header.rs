use super::{Header, Surface};
use crate::components::chrome::metrics;
use crate::layout::{self, Tile};

pub(super) const TOGGLE_GAP: f32 = metrics::BUTTON / 2.;
const MENU_WITH_ACTIVITY: f32 = metrics::PANE_BUTTON + metrics::ACTIVITY_DOT + metrics::STEP;

const TEXT_SPACE: f32 = 2. * (metrics::STEP + metrics::LABEL);
pub(super) const LABEL_WIDTH: f32 = MENU_WITH_ACTIVITY + TEXT_SPACE;
pub(super) const LABEL_WITH_ICON: f32 = LABEL_WIDTH + metrics::ICON + metrics::STEP;

struct TitleInsets {
    left: f32,
    right: f32,
}

#[derive(Clone, Copy)]
pub(super) struct TitleLayout {
    pub(super) left: f32,
    pub(super) right: f32,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) minimum_width: f32,
}
