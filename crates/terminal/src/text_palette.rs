//! Map displayed text to the active theme, without changing the VT palette.
//! Only explicitly configured entries are candidates. Xterm's implicit color
//! cube still resolves indexed input, but does not dilute a 16-color theme.

use crate::theme::TerminalColors;
use ghostty_vt::style::{Palette, RgbColor};
use ghostty_vt::terminal::{ColorScheme, Terminal};

const SLOTS: usize = 256;

pub(super) struct TextPalette {
    colors: Box<[u32]>,
    cache: [Option<Match>; SLOTS],
}

#[derive(Clone, Copy)]
struct Match {
    source: u32,
    background: u32,
    color: u32,
}

impl TextPalette {
    pub(super) fn for_theme(theme: &TerminalColors) -> Option<Box<Self>> {
        if !theme.force_palette_for_text || theme.palette.is_empty() {
            return None;
        }

        Some(Box::new(Self {
            colors: theme.palette.values().copied().collect(),
            cache: [None; SLOTS],
        }))
    }

    pub(super) fn match_text(&mut self, source: u32, background: u32) -> u32 {
        if source == background {
            return source;
        }

        let key = source ^ (source >> 8) ^ (source >> 16);
        let slot = &mut self.cache[key as usize % SLOTS];
        if let Some(hit) = *slot
            && hit.source == source
            && hit.background == background
        {
            return hit.color;
        }

        let color = self
            .colors
            .iter()
            .copied()
            .filter(|&color| color != background)
            .min_by_key(|&color| distance(source, color))
            .unwrap_or(source);
        *slot = Some(Match {
            source,
            background,
            color,
        });

        color
    }
}

const fn distance(left: u32, right: u32) -> u32 {
    let [_, r1, g1, b1] = left.to_be_bytes();
    let [_, r2, g2, b2] = right.to_be_bytes();

    let red = r1.abs_diff(r2) as u32;
    let green = g1.abs_diff(g2) as u32;
    let blue = b1.abs_diff(b2) as u32;

    red * red + green * green + blue * blue
}

pub(super) fn configure(
    term: &mut Terminal,
    colors: &TerminalColors,
) -> Result<(), ghostty_vt::Error> {
    let rgb = |hex: u32| {
        let [_, r, g, b] = hex.to_be_bytes();
        RgbColor { r, g, b }
    };

    let mut palette = Palette::default();
    for (&index, &hex) in &colors.palette {
        palette.0[usize::from(index)] = rgb(hex);
    }

    term.set_default_color_palette(Some(palette))?
        .set_default_fg_color(Some(rgb(colors.foreground)))?
        .set_default_bg_color(Some(rgb(colors.background)))?
        .set_default_cursor_color(Some(rgb(colors.cursor)))?;

    term.set_color_scheme(Some(if colors.light {
        ColorScheme::Light
    } else {
        ColorScheme::Dark
    }));

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::TextPalette;
    use crate::theme::TerminalColors;

    fn theme() -> TerminalColors {
        TerminalColors {
            force_palette_for_text: true,
            palette: [(7, 0x00_00_20), (4, 0x00_00_10)].into(),
            ..TerminalColors::default()
        }
    }

    #[test]
    fn equal_distances_prefer_the_lower_index_unless_it_hides_the_text() {
        let mut palette = TextPalette::for_theme(&theme()).unwrap();
        assert_eq!(palette.match_text(0x18, 0), 0x10);
        assert_eq!(palette.match_text(0x18, 0x10), 0x20);
        assert_eq!(palette.match_text(0x18, 0x18), 0x18);
        assert_eq!(palette.match_text(0x18, 0), 0x10);
    }

    #[test]
    fn collisions_and_gradients_cannot_alias_another_input_or_grow_the_table() {
        let mut palette = TextPalette::for_theme(&theme()).unwrap();
        for source in 0..=u16::MAX {
            let source = u32::from(source);
            let expected = if source & 255 <= 0x18 { 0x10 } else { 0x20 };
            assert_eq!(palette.match_text(source, 0x01_00_00), expected);
        }

        assert_eq!(palette.cache.len(), 256);
    }

    #[test]
    fn a_disabled_or_empty_palette_needs_no_cache() {
        assert!(TextPalette::for_theme(&TerminalColors::default()).is_none());

        let mut colors = theme();
        colors.palette.clear();
        assert!(TextPalette::for_theme(&colors).is_none());

        colors.palette.insert(15, 0x14_15_17);
        let mut palette = TextPalette::for_theme(&colors).unwrap();
        assert_eq!(palette.match_text(0x77_66_55, 0x14_15_17), 0x77_66_55);
    }
}
