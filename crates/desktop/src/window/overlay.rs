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
    pinch_scale: Option<f32>,
}

impl Overlay {
    pub(super) fn finish_pinch(&mut self, phase: gpui::TouchPhase, delta: f32) -> Option<f32> {
        use gpui::TouchPhase;
        match phase {
            TouchPhase::Started => self.pinch_scale = Some(1. + delta),
            TouchPhase::Moved => *self.pinch_scale.as_mut()? *= 1. + delta,
            TouchPhase::Ended => return Some(self.pinch_scale.take()? * (1. + delta)),
            TouchPhase::Cancelled => self.pinch_scale = None,
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Overlay;
    use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};

    #[test]
    fn pinch_commits_once_and_ignores_cancelled_gestures() {
        let mut overlay = Overlay::default();
        assert_eq!(overlay.finish_pinch(Started, -0.25), None);
        assert_eq!(overlay.finish_pinch(Moved, -0.5), None);
        assert_eq!(overlay.finish_pinch(Ended, 0.), Some(0.375));
        assert_eq!(overlay.finish_pinch(Ended, 0.), None);
        assert_eq!(overlay.finish_pinch(Started, -0.5), None);
        assert_eq!(overlay.finish_pinch(Cancelled, 0.), None);
        assert_eq!(overlay.finish_pinch(Ended, 0.), None);
        assert_eq!(overlay.finish_pinch(Started, 0.), None);
        assert_eq!(overlay.finish_pinch(Ended, 0.5), Some(1.5));
    }
}
