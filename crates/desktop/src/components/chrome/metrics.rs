//! Layout dimensions in logical pixels. Use the same spacing for measurement and paint.

use crate::components::navigation::WORKSPACE_GUTTER;

#[expect(
    clippy::cast_precision_loss,
    reason = "The workspace gutter is a small integer constant"
)]
pub(super) const GUTTER: f32 = WORKSPACE_GUTTER as f32;

/// Half the gap between panes. A shared edge gets one step from each pane.
pub const STEP: f32 = GUTTER / 2.;
/// Space occupied by a pane outline, including a hidden outline.
pub const BORDER: f32 = 1.;

/// Use logical points for touch controls on both mobile platforms.
pub const TOUCH: bool = cfg!(any(target_os = "ios", target_os = "android"));
/// Minimum height for touch actions in the workspace and menus.
pub const TOUCH_TARGET: f32 = 11. * STEP;

/// Height of the top strip that contains the window controls.
pub const WINDOW_CONTROLS_HEIGHT: f32 = 11. * STEP;
/// Pane title and controls share this row.
pub const HEADER_HEIGHT: f32 = 8. * STEP;
/// Vertical center of the top row of framed panes.
pub const HEADER_CENTER: f32 = GUTTER + BORDER + HEADER_HEIGHT / 2.;

/// Insets for a flex row whose children must line up with the pane title.
#[must_use]
pub fn header_padding(height: f32) -> (f32, f32) {
    let offset = HEADER_CENTER.mul_add(2., -height);
    (offset.max(0.), (-offset).max(0.))
}

/// Side length of a toolbar button and its pointer target.
pub const BUTTON: f32 = if TOUCH {
    TOUCH_TARGET
} else {
    HEADER_HEIGHT - STEP
};
/// Side length of an action inside a pane header.
pub const PANE_BUTTON: f32 = HEADER_HEIGHT - GUTTER;
/// Diameter of a pane or tab activity dot.
pub const ACTIVITY_DOT: f32 = STEP + BORDER;
/// Standard Lucide icon size.
pub const ICON: f32 = if TOUCH { 20. } else { 4. * STEP };
/// Font size of a tab or pane label.
pub const LABEL: f32 = if TOUCH { 16. } else { 13. };
/// Size for session headings, relative time and supporting text.
pub const CAPTION: f32 = LABEL - 1.5;
/// A sidebar row leaves one point above and below its selection background.
pub const ROW_HEIGHT: f32 = if TOUCH {
    TOUCH_TARGET
} else {
    HEADER_HEIGHT - BORDER - BORDER
};

/// Width of the square terminal icon in each tab row.
pub const TAB_ICON: f32 = 5. * STEP;
/// Text-only rows start at the leading edge of a tab icon.
pub const TEXT_INSET: f32 = TAB_ICON_CENTER - TAB_ICON / 2.;
/// Center of the leading icon relative to the start of a tab row.
pub const TAB_ICON_CENTER: f32 = TAB_ICON;
/// Start of both the tab title and its host label.
pub const TAB_LABEL_START: f32 = TAB_ICON_CENTER + TAB_ICON / 2. + GUTTER - BORDER;

/// Horizontal padding that centers an icon on the tab icon column.
#[must_use]
pub const fn tab_icon_padding(size: f32, border: f32) -> f32 {
    TAB_ICON_CENTER - size / 2. - border
}

/// Gap from the right edge of a centered icon to the text column.
#[must_use]
pub const fn tab_label_gap(size: f32) -> f32 {
    TAB_LABEL_START - TAB_ICON_CENTER - size / 2.
}

/// Space between independent control groups.
pub const BUTTON_GAP: f32 = GUTTER;
/// Distance between the centers of full-size controls, including the sidebar toggle.
pub const BUTTON_PITCH: f32 = BUTTON + BUTTON_GAP;
/// Align each row of related sidebar actions to the same square grid as a tab.
pub const SIDEBAR_PITCH: f32 = ROW_HEIGHT;
/// Preserve the full hit target when the sidebar gets narrower.
pub const SIDEBAR_GAP: f32 = SIDEBAR_PITCH - BUTTON;

/// Keep the first and last toolbar centers as far from the side as from the top.
pub const BUTTON_INSET: f32 = HEADER_CENTER - BUTTON / 2.;

const WINDOW_RADIUS: f32 = 21.;
/// Radius of a pane that sits one gutter inside the window.
pub const PANE_RADIUS: f32 = WINDOW_RADIUS - GUTTER;
/// Distance from the destination pane's edge to its drop highlight.
pub const DROP_INSET: f32 = STEP - BORDER;

/// Space between a palette's outline and its input.
pub const FIELD_INSET: f32 = GUTTER;
/// A search field and its frame share a corner center.
pub const FIELD_RADIUS: f32 = PANE_RADIUS - BORDER - FIELD_INSET;

/// Radius of a pane background or header inside the outline.
#[must_use]
pub fn pane_radius(inset: f32) -> f32 {
    (PANE_RADIUS - inset).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_surfaces_share_their_corner_center() {
        for border in [0., 0.5, BORDER] {
            assert_eq!(GUTTER + border + pane_radius(border), WINDOW_RADIUS);
        }

        assert_eq!(pane_radius(WINDOW_RADIUS), 0.);
        assert_eq!(BORDER + FIELD_INSET + FIELD_RADIUS, PANE_RADIUS);
        assert_eq!(DROP_INSET + pane_radius(DROP_INSET), PANE_RADIUS);
    }

    #[test]
    fn host_and_tab_labels_start_on_the_same_column() {
        for (size, border) in [(ICON, 0.), (TAB_ICON, BORDER)] {
            let start = border + tab_icon_padding(size, border);
            assert_eq!(start + size / 2., TAB_ICON_CENTER);
            assert_eq!(start + size + tab_label_gap(size), TAB_LABEL_START);
        }

        assert_eq!(BORDER + tab_icon_padding(TAB_ICON, BORDER), TEXT_INSET);
    }

    #[test]
    fn centered_icons_and_targets_land_on_the_pixel_grid() {
        for size in [HEADER_HEIGHT, BUTTON, PANE_BUTTON, ICON] {
            assert_eq!((HEADER_CENTER - size / 2.).fract(), 0.);
        }

        assert_eq!(BUTTON_INSET + BUTTON / 2., HEADER_CENTER);
    }
}
