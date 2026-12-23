use crate::components::chrome::metrics::{HEADER_HEIGHT, STEP};
use crate::components::navigation;
use gpui::Keystroke;

pub(super) const INSET: f32 = 2. * STEP;
pub(super) const CARD_INSET: f32 = 1.5 * STEP;
const PADDING: f32 = INSET * 2.;
const MIN_HEIGHT: f32 = 4. * HEADER_HEIGHT;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Grid {
    pub columns: usize,
    pub rows: usize,
    pub cell_width: f32,
    pub row_height: f32,
}

impl Grid {
    pub(super) fn new(count: usize, width: f32, height: f32) -> Self {
        let units = |n| f32::from(u16::try_from(n).expect("the tab limit bounds the grid"));
        let columns = columns(count, width);
        let rows = count.div_ceil(columns);
        let cell_width = (width - PADDING).max(0.) / units(columns);

        let available = (height - PADDING) / units(rows.max(1));
        let row_height = cell_width
            .mul_add(0.62, HEADER_HEIGHT)
            .min(available)
            .floor()
            .max(MIN_HEIGHT);

        Self {
            columns,
            rows,
            cell_width,
            row_height,
        }
    }
}

pub(super) fn columns(count: usize, width: f32) -> usize {
    let square = count.saturating_sub(1).isqrt() + 1;
    navigation::slots(width, 320.).clamp(1, square)
}

pub(super) fn selected_index<T: Eq + Copy>(tabs: &[T], selected: Option<T>, active: T) -> usize {
    let position = |target| tabs.iter().position(|&index| index == target);
    selected
        .and_then(position)
        .or_else(|| position(active))
        .unwrap_or(0)
}

pub(super) fn navigate(at: usize, count: usize, columns: usize, key: &Keystroke) -> Option<usize> {
    let last = count.saturating_sub(1);
    Some(match key.key.as_str() {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(last),
        "up" => at.checked_sub(columns).unwrap_or(at),
        "down" if at / columns < last / columns => (at + columns).min(last),
        "down" => at,
        "home" => 0,
        "end" => last,

        "tab" if key.modifiers.shift => at.checked_sub(1).unwrap_or(last),
        "tab" if at == last => 0,
        "tab" => at + 1,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Grid, Keystroke, MIN_HEIGHT, PADDING};
    use std::num::ParseIntError;

    #[test]
    fn lean_overview_focus() -> Result<(), ParseIntError> {
        for line in include_str!("../../../tests/fixtures/overview-focus.tsv").lines() {
            let [rows, selected, active, row]: [&str; 4] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let tabs: Vec<_> = rows
                .trim_start_matches('-')
                .bytes()
                .map(|key| usize::from(key - b'0'))
                .collect();
            let target = (selected != "-").then(|| selected.parse()).transpose()?;

            assert_eq!(
                super::selected_index(&tabs, target, active.parse()?),
                row.parse::<usize>()?,
                "{line}"
            );
        }

        Ok(())
    }

    #[test]
    fn lean_overview_navigation() -> Result<(), ParseIntError> {
        let names = [
            "left",
            "right",
            "up",
            "down",
            "home",
            "end",
            "shift-tab",
            "tab",
        ];
        let keys = names.map(|key| Keystroke::parse(key).unwrap());

        for line in include_str!("../../../tests/fixtures/overview-grid.tsv").lines() {
            let values = line
                .split('\t')
                .map(str::parse::<usize>)
                .collect::<Result<Vec<_>, _>>()?;
            let [count, width, current, expected @ ..] = values.as_slice() else {
                panic!("Missing grid dimensions in {line}")
            };

            let actual = keys
                .each_ref()
                .map(|key| super::navigate(*current, *count, *width, key).expect("navigation key"));
            assert_eq!(actual, expected, "{line}");
        }

        Ok(())
    }

    #[test]
    fn overview_rows_fit_until_the_previews_reach_their_minimum() {
        for count in 1..=32 {
            for width in [320., 580., 1120., 1800.] {
                for height in [180., 335., 676., 921.] {
                    let grid = Grid::new(count, width, height);
                    let rows = f32::from(u16::try_from(grid.rows).unwrap());
                    let available = height - PADDING;

                    assert!(grid.row_height >= MIN_HEIGHT);
                    if rows * MIN_HEIGHT <= available {
                        assert!(rows * grid.row_height <= available);
                    } else {
                        assert_eq!(grid.row_height, MIN_HEIGHT);
                    }
                }
            }
        }
    }

    #[test]
    fn only_navigation_keys_reveal_a_card_after_manual_scrolling() {
        let target = |key| super::navigate(15, 16, 3, &Keystroke::parse(key).unwrap());
        assert_eq!(target("q"), None);
        assert_eq!(target("down"), Some(15));
        assert_eq!(target("right"), Some(15));
        assert_eq!(target("end"), Some(15));
        assert_eq!(target("up"), Some(12));
    }

    #[test]
    fn grid_fits_the_window() {
        assert_eq!(super::columns(7, 500.), 1);
        assert_eq!(super::columns(7, 1120.), 3);
        assert_eq!(super::columns(2, 1600.), 2);
    }
}
