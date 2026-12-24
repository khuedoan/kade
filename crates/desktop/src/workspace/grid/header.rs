use super::{Header, Surface};
use crate::components::chrome;
use crate::components::chrome::metrics;
use crate::components::navigation::PaneBounds;
use crate::layout::{self, Tile};
use crate::resume::PanePreferences;
use crate::window::Desktop;

pub(super) const TOGGLE_GAP: f32 = metrics::BUTTON / 2.;
const MENU_WITH_ACTIVITY: f32 = metrics::PANE_BUTTON + metrics::ACTIVITY_DOT + metrics::STEP;

const TEXT_SPACE: f32 = 2. * (metrics::STEP + metrics::LABEL);
pub(super) const LABEL_WIDTH: f32 = MENU_WITH_ACTIVITY + TEXT_SPACE;
pub(super) const LABEL_WITH_ICON: f32 = LABEL_WIDTH + metrics::ICON + metrics::STEP;

struct TitleInsets {
    left: f32,
    right: f32,
}

impl TitleInsets {
    fn minimum(&self) -> f32 {
        self.left + MENU_WITH_ACTIVITY + self.right
    }

    fn space(&self, inner: f32, preferred: &Self) -> (f32, f32, f32) {
        let spare = (inner - self.minimum()).max(0.);
        let left = preferred.left.min(self.left + spare);
        let right = preferred.right.min(self.right + spare);
        (left, right, inner - left - right)
    }
}

#[derive(Clone, Copy)]
pub(super) struct TitleLayout {
    pub(super) left: f32,
    pub(super) right: f32,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) minimum_width: f32,
}

impl TitleLayout {
    pub(super) fn new(
        app: &Desktop,
        tile: Tile,
        rect: PaneBounds,
        surface: Surface,
        header: Header,
        controls: (f32, f32),
    ) -> Self {
        let border = surface.border();
        let inner = border.mul_add(-2., layout::logical_pixels(rect.width().max(1)));
        let padding = TitleInsets {
            left: if app.settings.pane_style.compact {
                8.
            } else {
                10.
            },
            right: PanePreferences::PADDING,
        };

        let insets = |reduce: f32| {
            let (mut left, mut right) = controls;
            if !app.sidebar.tabs_open() && app.sidebar.focus_mode().is_none() {
                if app.settings.sidebar_on_right() {
                    right -= reduce;
                } else {
                    left -= reduce;
                }
            }

            TitleInsets {
                left: padding.left.max(left - border),
                right: padding.right.max(right - border),
            }
        };

        let required = insets(TOGGLE_GAP);
        let needs_menu = header != Header::Hidden;
        let minimum_width = if needs_menu {
            let gutters = layout::logical_pixels(tile.width - rect.width());
            border.mul_add(2., required.minimum() + gutters)
        } else {
            0.
        };
        let height = surface.title_height(rect.top);

        let stack = needs_menu.then_some(&padding);
        Self::fit(inner, height, minimum_width, &required, &insets(0.), stack)
    }

    fn fit(
        inner: f32,
        mut height: f32,
        minimum_width: f32,
        required: &TitleInsets,
        preferred: &TitleInsets,
        stack: Option<&TitleInsets>,
    ) -> Self {
        let (left, right, width) = if let Some(padding) = stack
            && inner < required.minimum()
            && inner >= padding.minimum()
        {
            height += chrome::PANE_HEADER_HEIGHT;
            padding.space(inner, padding)
        } else {
            required.space(inner, preferred)
        };

        Self {
            left,
            right,
            width,
            height,
            minimum_width,
        }
    }

    pub(super) fn reserved_height(self, header: Header) -> f32 {
        if header == Header::Visible {
            self.height
        } else {
            0.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::titlebar;

    #[test]
    fn a_twenty_column_pane_keeps_its_menu_when_activity_starts() {
        let toggle_end = titlebar::AFTER_LIGHTS + metrics::BUTTON;
        let gutters = metrics::BUTTON_GAP + metrics::STEP;
        let insets = TitleInsets {
            left: toggle_end - metrics::BUTTON_GAP - metrics::BORDER,
            right: metrics::BUTTON_GAP,
        };
        let preferred = TitleInsets {
            left: insets.left + TOGGLE_GAP,
            right: insets.right,
        };

        for edge in 167_u16..=480 {
            let inner = metrics::BORDER.mul_add(-2., f32::from(edge) - gutters);
            let (start, _, width) = insets.space(inner, &preferred);
            assert!(start + metrics::BUTTON_GAP + metrics::BORDER >= toggle_end);
            assert!(width >= MENU_WITH_ACTIVITY);

            let mirror = |edge: &TitleInsets| TitleInsets {
                left: edge.right,
                right: edge.left,
            };
            assert_eq!(mirror(&insets).space(inner, &mirror(&preferred)).2, width);
        }
    }

    #[test]
    fn hiding_the_sidebar_can_require_a_second_row_without_resizing_the_split() {
        let required = TitleInsets {
            left: 112.,
            right: 8.,
        };
        let padding = TitleInsets {
            left: 10.,
            right: 8.,
        };
        let height = chrome::PANE_HEADER_HEIGHT;
        let fit =
            |width| TitleLayout::fit(width, height, 167., &required, &required, Some(&padding));

        let narrow = fit(120.);
        assert_eq!(narrow.reserved_height(Header::Visible), 2. * height);
        assert_eq!(narrow.width, 102.);
        assert_eq!(narrow.reserved_height(Header::OnHover), 0.);

        let exact = fit(required.minimum());
        assert_eq!(exact.height, height);
        assert_eq!(exact.width, MENU_WITH_ACTIVITY);
    }

    #[test]
    fn floating_title_moves_continuously_past_the_sidebar_toggle() {
        let toggle_end = titlebar::AFTER_LIGHTS + metrics::BUTTON;
        let mut last = None;

        for x in 80_u16..=160 {
            let origin = f32::from(x) + metrics::BORDER;
            let bounds = |gap: f32| TitleInsets {
                left: (toggle_end + gap - origin).max(10.),
                right: metrics::BUTTON_GAP,
            };
            let start = origin + bounds(0.).space(320., &bounds(TOGGLE_GAP)).0;

            if let Some(previous) = last {
                assert!((0.0..=1.).contains(&(start - previous)));
            }
            last = Some(start);
        }
    }
}
