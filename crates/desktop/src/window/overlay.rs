//! The surfaces that open above the workspace.

use crate::actions::Palette;
use crate::tabs::close::CloseReview;
use crate::tabs::overview::Overview;

/// At most one of these receives keyboard input.
#[derive(Default)]
pub(crate) struct Overlay {
    pub(crate) palette: Option<Palette>,
    pub(crate) close_review: Option<CloseReview>,
    pub(crate) tab_overview: Option<Overview>,
}
