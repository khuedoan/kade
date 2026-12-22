use super::{Layout, Navigation, Tile};
use crate::components::navigation::PaneBounds;
use crate::cycle::Cycle;
use kade_config::commands::Direction;
use kade_protocol::api::window::SplitPolicy::{AnchorOnly, AutoBalance};
use kade_protocol::api::window::{
    FloatingBounds, FloatingEdit, FloatingPane, PanePlacement, SplitAxis, SplitPlacement,
    SplitRatio,
};
use std::collections::BTreeSet;

#[test]
fn closing_nested_panes_keeps_focus_in_the_nearest_surviving_split() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let left = layout.add(&mut pane_ids);
    let top = layout.add(&mut pane_ids);
    layout.add_pane_along(crate::test_pane(3), SplitAxis::Vertical);
    layout.add_pane_along(crate::test_pane(4), SplitAxis::Horizontal);

    layout.retain(|id| id != crate::test_pane(4));
    assert_eq!(layout.focused(), Some(crate::test_pane(3)));

    layout.retain(|id| id != crate::test_pane(3));
    assert_eq!(layout.focused(), Some(top));

    layout.add_pane_along(crate::test_pane(5), SplitAxis::Vertical);
    layout.focus_pane(top);
    layout.retain(|id| id != top);
    assert_eq!(layout.focused(), Some(crate::test_pane(5)));

    layout.retain(|id| id != left);
    assert_eq!(layout.focused(), Some(crate::test_pane(5)));
}

#[test]
fn closing_a_right_column_keeps_the_adjacent_column_focused() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let first = layout.add(&mut pane_ids);
    let last = layout.add(&mut pane_ids);
    layout.focus_pane(first);
    let middle = layout.add(&mut pane_ids);

    layout.focus_pane(last);
    layout.retain(|id| id != last);
    assert_eq!(layout.focused(), Some(middle));
}

#[test]
fn a_custom_column_width_does_not_prevent_balancing_rows() {
    let mut layout = Layout::new();
    layout.insert_pane(crate::test_pane(1), SplitAxis::Horizontal, AutoBalance);
    layout.insert_pane(crate::test_pane(2), SplitAxis::Horizontal, AutoBalance);

    let bounds = PaneBounds::new(1500, 900);
    let divider = layout.layers(bounds, None, None)[0].dividers[0];
    layout.resize_divider(divider, 1055).unwrap();

    layout.insert_pane(crate::test_pane(3), SplitAxis::Vertical, AutoBalance);
    layout.insert_pane(crate::test_pane(4), SplitAxis::Vertical, AutoBalance);

    let tiles = layout.display_tiles(1500, 900);
    assert_eq!(tiles[0].width, 1055);
    assert!(tiles[1..].iter().all(|tile| tile.height == 300));
}

#[test]
fn a_manual_thirty_three_percent_is_not_an_equal_third() {
    let mut layout = Layout::new();
    for id in (1..=3).map(crate::test_pane) {
        layout.insert_pane(id, SplitAxis::Horizontal, AutoBalance);
    }

    let mut shared = layout.share(&[1, 2, 3].map(crate::test_pane)).unwrap();
    assert!(shared.resize_divider(0, 1, SplitRatio::from_percent(33).unwrap()));
    layout.apply_shared(&shared, &[1, 2, 3].map(crate::test_pane));
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 495);

    layout.insert_pane(crate::test_pane(4), SplitAxis::Horizontal, AutoBalance);
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 495);
}

#[test]
fn balance_counts_only_the_columns_in_the_visible_layer() {
    let mut layout = Layout::new();
    for id in (1..=3).map(crate::test_pane) {
        layout.insert_pane(id, SplitAxis::Horizontal, AutoBalance);
    }

    layout.toggle_floating(1500, 900);
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 750);

    layout.balance();
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 750);

    layout.toggle_floating(1500, 900);
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 500);
}

#[test]
fn balance_gives_adjacent_columns_equal_space_and_keeps_stacked_rows_together() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    for _ in 0..3 {
        layout.add(&mut pane_ids);
    }

    layout.add_pane_along(crate::test_pane(4), SplitAxis::Vertical);
    layout.balance();

    let tiles = layout.display_tiles(1500, 800);
    assert_eq!(tiles.iter().map(|t| t.width).collect::<Vec<_>>(), [500; 4]);
    assert_eq!((tiles[2].height, tiles[3].height), (400, 400));
}

#[test]
fn automatic_splits_keep_columns_equal_when_a_pane_opens_or_closes() {
    let mut layout = Layout::new();
    let widths = |layout: &Layout| {
        layout
            .display_tiles(1500, 800)
            .into_iter()
            .map(|t| t.width)
            .collect::<Vec<_>>()
    };

    for id in (1..=4).map(crate::test_pane) {
        layout.insert_pane(id, SplitAxis::Horizontal, AutoBalance);
    }
    assert_eq!(widths(&layout), [375; 4]);

    layout.retain(|id| id != crate::test_pane(2));
    assert_eq!(widths(&layout), [500; 3]);

    layout.retain(|id| id != crate::test_pane(4));
    assert_eq!(widths(&layout), [750; 2]);

    layout.insert_pane(crate::test_pane(5), SplitAxis::Horizontal, AnchorOnly);
    assert_eq!(widths(&layout), [750, 375, 375]);
}

#[test]
fn automatic_splits_respect_a_five_point_manual_adjustment() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    layout.add(&mut pane_ids);
    layout.add(&mut pane_ids);

    let bounds = PaneBounds::new(1520, 800);
    let divider = layout.layers(bounds, None, None)[0].dividers[0];
    layout.resize_divider(divider, 765).unwrap();

    layout.insert_pane(crate::test_pane(3), SplitAxis::Horizontal, AutoBalance);
    assert_eq!(layout.display_tiles(1520, 800)[0].width, 765);

    layout.retain(|id| id != crate::test_pane(3));
    assert_eq!(layout.display_tiles(1520, 800)[0].width, 765);
}

#[test]
fn inserting_above_the_right_pane_keeps_the_parent_divider_and_terminal_ids() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let left = layout.add(&mut pane_ids);
    let right = layout.add(&mut pane_ids);
    let bounds = PaneBounds::new(1520, 800);
    let divider = layout.layers(bounds, None, None)[0].dividers[0];
    assert_eq!(
        layout.resize_divider(divider, 765).map(SplitRatio::percent),
        Some(50)
    );

    let top = crate::test_pane(3);
    layout.insert_pane(
        top,
        SplitPlacement::Before(SplitAxis::Vertical),
        AutoBalance,
    );
    let tiles = layout.display_tiles(1520, 800);
    let [first, second, third] = &tiles[..] else {
        panic!("expected the left column and two rows on the right");
    };
    assert_eq!([first.id, second.id, third.id], [left, top, right]);
    assert_eq!(layout.focused(), Some(top));
    assert_eq!(first.width, 765);
    assert_eq!(second.x, 765);
    assert_eq!(third.x, 765);
    assert_eq!(second.y + second.height, third.y);
}

#[test]
fn a_five_point_drag_on_a_wide_window_survives_the_host_echo() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    layout.add(&mut pane_ids);
    layout.add(&mut pane_ids);

    let bounds = PaneBounds::new(1520, 800);
    let divider = layout.layers(bounds, None, None)[0].dividers[0];
    assert_eq!(
        layout.resize_divider(divider, 765).map(SplitRatio::percent),
        Some(50)
    );
    let width = |layout: &Layout| layout.display_tiles(1520, 800)[0].width;
    assert_eq!(width(&layout), 765);

    let tree = layout.share(&[1, 2].map(crate::test_pane)).unwrap();
    let mut restored = layout;
    restored.apply_shared(&tree, &[1, 2].map(crate::test_pane));
    assert_eq!(width(&restored), 765);

    assert_eq!(
        restored.place(
            divider.first,
            divider.second,
            PanePlacement::Swap,
            AnchorOnly
        ),
        Some(PanePlacement::Swap)
    );
    assert_eq!(width(&restored), 765);

    restored.balance();
    assert_eq!(width(&restored), 760);
}
