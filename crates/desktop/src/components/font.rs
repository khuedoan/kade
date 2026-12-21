use crate::components::navigation;
use gpui::{Bounds, Font, FontStyle, FontWeight, Pixels, Point, SharedString};
use kade_config::theme::{CursorStyle, MAX_FONT_SIZE, MIN_FONT_SIZE};
use kade_protocol::terminal::GridSize;

/// Terminal font size in points, limited to the supported zoom range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FontSize(u8);

impl Default for FontSize {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl FontSize {
    /// Default size of 12 points.
    pub(crate) const DEFAULT: Self = Self(12);

    /// Use the default for requests outside 8 through 40 points.
    #[must_use]
    pub(crate) fn from_points(points: i32) -> Self {
        match u8::try_from(points) {
            Ok(points @ MIN_FONT_SIZE..=MAX_FONT_SIZE) => Self(points),
            _ => Self::default(),
        }
    }

    /// Return the effective point size after validation.
    #[must_use]
    pub(crate) const fn points(self) -> u8 {
        self.0
    }

    /// Scale the default grid and cursor settings for the supplied font family.
    pub(crate) fn metrics(self, font_family: impl Into<SharedString>) -> Metrics {
        let font_size = f32::from(self.0);
        let scale = font_size / 14.;

        Metrics {
            cursor_style: CursorStyle::default(),
            cursor_blink: false,

            cell_width: 8.5 * scale,
            line_height: 19. * scale,
            font_size,

            font: gpui::font(font_family),
            font_bold_family: None,
            font_italic_family: None,
            font_bold_italic_family: None,
        }
    }
}

/// Font and cursor settings for a terminal grid. Distances are in logical pixels.
#[derive(Clone, PartialEq)]
pub(crate) struct Metrics {
    /// Default cursor shape when the program leaves it unspecified.
    pub(crate) cursor_style: CursorStyle,
    /// Default blink setting before program overrides.
    pub(crate) cursor_blink: bool,

    /// Horizontal advance of a single cell.
    pub(crate) cell_width: f32,
    /// Vertical advance of one row.
    pub(crate) line_height: f32,

    /// Text size used to shape terminal glyphs.
    pub(crate) font_size: f32,
    /// Base font for regular text.
    pub(crate) font: Font,
    /// Optional family override for bold text.
    pub(crate) font_bold_family: Option<SharedString>,
    /// Optional family override for italic text.
    pub(crate) font_italic_family: Option<SharedString>,
    /// Optional family override for text that is both bold and italic.
    pub(crate) font_bold_italic_family: Option<SharedString>,
}

impl Metrics {
    pub(super) fn styled_font(&self, bold: bool, italic: bool) -> Font {
        let mut font = self.font.clone();
        let family = match (bold, italic) {
            (true, true) => &self.font_bold_italic_family,
            (true, false) => &self.font_bold_family,
            (false, true) => &self.font_italic_family,
            (false, false) => return font,
        };

        if let Some(family) = family {
            font.family = family.clone();
        }

        if bold {
            font.weight = FontWeight::BOLD;
        }

        if italic {
            font.style = FontStyle::Italic;
        }

        font
    }

    /// Return the column and row from the top left of the terminal.
    /// Positions above or to the left of the grid map to the first cell on that axis.
    #[must_use]
    pub(crate) fn cell_at(&self, position: Point<Pixels>, bounds: Bounds<Pixels>) -> (u16, u16) {
        let relative = position - bounds.origin;
        let offset = self.cells(f32::from(relative.x), f32::from(relative.y));
        (offset.columns, offset.rows)
    }

    /// Count complete rows and columns within the limits of the terminal protocol.
    #[must_use]
    pub(crate) fn grid_size(&self, width: f32, height: f32) -> GridSize {
        self.cells(width, height).clamped()
    }

    fn cells(&self, width: f32, height: f32) -> GridSize {
        let count = |space, unit| u16::try_from(navigation::slots(space, unit)).unwrap_or(u16::MAX);
        GridSize {
            columns: count(width, self.cell_width),
            rows: count(height, self.line_height),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use gpui::{point, px, size};

    #[test]
    fn pointer_and_grid_agree_at_fractional_cell_edges() {
        let metrics = FontSize::from_points(14).metrics("Fira Mono");
        let bounds = Bounds::new(point(px(15.), px(40.)), size(px(170.), px(190.)));
        let cell = |x, y| metrics.cell_at(point(px(x), px(y)), bounds);

        assert_eq!(cell(14., 36.), (0, 0));
        assert_eq!(cell(23.49, 59.), (0, 1));
        assert_eq!(cell(23.5, 58.99), (1, 0));

        assert_eq!(
            metrics.grid_size(170., 190.),
            GridSize {
                columns: 20,
                rows: 10
            }
        );
        assert_eq!(
            metrics.grid_size(169.99, 189.99),
            GridSize {
                columns: 19,
                rows: 9
            }
        );

        assert_eq!(
            metrics.grid_size(-1., 0.),
            GridSize {
                columns: 1,
                rows: 1
            }
        );
        assert_eq!(metrics.grid_size(f32::MAX, f32::MAX), GridSize::MAX);
    }

    #[test]
    fn only_font_sizes_in_the_supported_range_apply() {
        for points in 8..=40 {
            assert_eq!(i32::from(FontSize::from_points(points).points()), points);
        }

        assert_eq!(FontSize::from_points(41), FontSize::DEFAULT);
        assert_eq!(FontSize::from_points(7), FontSize::DEFAULT);
    }
}
