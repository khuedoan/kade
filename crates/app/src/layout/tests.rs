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

#[test]
fn a_same_axis_drop_preserves_a_five_point_divider_adjustment() {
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

    assert_eq!(
        layout.place(left, right, PanePlacement::Left, AutoBalance),
        None
    );
    assert_eq!(layout.ordered_panes(), [left, right]);
    assert_eq!(layout.display_tiles(1520, 800)[0].width, 765);

    assert_eq!(
        layout.place(left, right, PanePlacement::Right, AutoBalance),
        Some(PanePlacement::Swap)
    );
    assert_eq!(layout.ordered_panes(), [right, left]);
    assert_eq!(layout.display_tiles(1520, 800)[0].width, 765);

    assert_eq!(
        layout.place(left, right, PanePlacement::Above, AutoBalance),
        Some(PanePlacement::Above)
    );
    assert_eq!(layout.ordered_panes(), [left, right]);
    assert_eq!(layout.display_tiles(1520, 800)[0].height, 400);
}

#[test]
fn host_balance_clears_a_local_adjustment_at_the_same_percentage() {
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

    let mut tree = layout.share(&[1, 2].map(crate::test_pane)).unwrap();
    tree.balance();
    layout.apply_shared(&tree, &[1, 2].map(crate::test_pane));
    assert_eq!(layout.display_tiles(1520, 800)[0].width, 760);
}

#[test]
fn docking_a_split_by_its_child_preserves_the_manual_divider_and_focus() {
    let mut layout = Layout::new();
    layout.add_pane(crate::test_pane(81));
    layout.add_pane(crate::test_pane(7));
    let bounds = PaneBounds::new(1441, 801);
    let divider = layout.layers(bounds, None, None)[0].dividers[0];
    layout.resize_divider(divider, 539).unwrap();

    assert!(layout.toggle_floating(1441, 801));
    layout.add_pane_along(crate::test_pane(53), SplitAxis::Vertical);
    assert!(layout.place_split(crate::test_pane(7), None));
    let separate = layout.next_floating_bounds(1441, 801);
    layout.add_pane(crate::test_pane(14));
    assert!(layout.place_split(crate::test_pane(53), Some(separate)));

    let ids = [14, 81, 53, 7].map(crate::test_pane);
    let groups = layout.share_floating(&ids);
    assert_eq!(groups[0].splits, [2]);
    assert_eq!(groups[1].bounds, separate);
    assert!(!layout.apply_shared_floating(&groups, &ids));

    layout.toggle_zoom();
    assert!(layout.edit_floating(FloatingEdit::MinimizeAll));
    assert!(!layout.zoomed());
    assert_eq!(layout.focused(), Some(crate::test_pane(81)));

    layout.focus_pane(crate::test_pane(53));
    assert!(layout.toggle_floating(1441, 801));
    assert!(!layout.is_floating(crate::test_pane(7)));
    assert_eq!(layout.focused(), Some(crate::test_pane(53)));
    assert_eq!(layout.last_minimized(), Some(crate::test_pane(14)));
    assert_eq!(layout.layers(bounds, None, None)[0].dividers[0].offset, 539);
}

#[test]
fn dragging_a_floating_split_leaves_docked_terminals_in_place() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    layout.add(&mut pane_ids);
    let left = layout.add(&mut pane_ids);
    layout.toggle_floating(1000, 800);
    layout.add(&mut pane_ids);
    assert!(layout.place_split(left, None));

    let bounds = PaneBounds::new(1000, 800);
    let before = layout.layers(bounds, None, None);
    let mut divider = before[1].dividers[0];
    divider.offset += 17;

    let preview = layout.layers(bounds, None, Some(divider));
    assert_eq!(preview[0].tiles, before[0].tiles);
    assert_eq!(preview[1].tiles[0].width, before[1].tiles[0].width + 17);
    assert_eq!(preview[1].tiles[1].width, before[1].tiles[1].width - 17);

    layout.resize_divider(divider, divider.offset).unwrap();
    assert_eq!(layout.layers(bounds, None, None)[1].tiles, preview[1].tiles);
}

#[test]
fn saved_split_keeps_its_geometry_after_divider_resize() -> serde_json::Result<()> {
    let tree = serde_json::from_value(serde_json::json!({
        "k":"s", "d":"x", "r":0.4,
        "a":{"k":"p","i":0},
        "b":{"k":"s","d":"y","r":0.6,"a":{"k":"p","i":1},"b":{"k":"p","i":2}}
    }))?;
    let mut layout = Layout::new();
    let ids = [9, 4, 7].map(crate::test_pane);
    layout.apply_shared(&tree, &ids);
    layout.focus_pane(crate::test_pane(7));
    let tiles = |layout: &Layout| {
        layout
            .display_tiles(801, 501)
            .into_iter()
            .map(|t| (t.id, t.x, t.y, t.width, t.height))
            .collect::<Vec<_>>()
    };

    assert_eq!(
        tiles(&layout),
        [
            (crate::test_pane(9), 0, 0, 320, 501),
            (crate::test_pane(4), 320, 0, 481, 300),
            (crate::test_pane(7), 320, 300, 481, 201)
        ]
    );

    let divider = layout.layers(PaneBounds::new(801, 501), None, None)[0].dividers[1];
    assert_eq!(
        layout.resize_divider(divider, 350).map(SplitRatio::percent),
        Some(70)
    );
    assert_eq!(
        tiles(&layout),
        [
            (crate::test_pane(9), 0, 0, 320, 501),
            (crate::test_pane(4), 320, 0, 481, 350),
            (crate::test_pane(7), 320, 350, 481, 151)
        ]
    );
    assert_eq!(layout.focused(), Some(crate::test_pane(7)));

    let saved = serde_json::to_value(layout.share(&ids).unwrap())?;
    let mut restored = Layout::new();
    restored.apply_shared(&serde_json::from_value(saved)?, &ids);
    assert_eq!(tiles(&restored), tiles(&layout));

    Ok(())
}

#[test]
fn a_remote_edit_keeps_only_unchanged_dividers_in_their_visible_layer() {
    let mut layout = Layout::new();
    let ids = [1, 2, 3, 4].map(crate::test_pane);
    for id in ids {
        layout.insert_pane(id, SplitAxis::Horizontal, AutoBalance);
    }

    layout.focus_pane(crate::test_pane(2));
    layout.toggle_floating(1940, 650);
    let bounds = PaneBounds::new(1940, 650);
    let left = |layout: &Layout| layout.layers(bounds, None, None)[0].dividers[0];
    let divider = left(&layout);
    assert_eq!(
        (divider.first, divider.second),
        (crate::test_pane(1), crate::test_pane(3))
    );
    assert_eq!(
        layout
            .resize_divider(divider, 1114)
            .map(SplitRatio::percent),
        Some(57)
    );

    let mut tree = layout.share(&ids).unwrap();
    assert!(tree.resize_divider(2, 3, SplitRatio::from_percent(55).unwrap()));
    layout.apply_shared(&tree, &ids);
    assert_eq!(left(&layout).offset, 1114);

    assert!(tree.resize_divider(0, 2, SplitRatio::from_percent(60).unwrap()));
    layout.apply_shared(&tree, &ids);
    assert_eq!(left(&layout).offset, 1164);

    assert!(tree.resize_divider(0, 2, SplitRatio::from_percent(57).unwrap()));
    layout.apply_shared(&tree, &ids);
    assert_eq!(left(&layout).offset, 1105);
}

#[test]
fn shared_split_preserves_geometry_with_new_local_ids() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut source = Layout::new();
    let first = source.add(&mut pane_ids);
    let second = source.add(&mut pane_ids);
    let divider = source.layers(PaneBounds::new(1000, 700), None, None)[0].dividers[0];
    assert_eq!(
        source.resize_divider(divider, 450).map(SplitRatio::percent),
        Some(45)
    );
    let layout = source.share(&[first, second]).unwrap();

    let mut target = Layout::new();
    target.add_pane(crate::test_pane(41));
    target.apply_shared(&layout, &[41, 42].map(crate::test_pane));
    assert_eq!(
        target.validated_panes(),
        Some(BTreeSet::from([41, 42].map(crate::test_pane)))
    );

    let expected = source.display_tiles(1000, 700);
    let actual = target.display_tiles(1000, 700);
    assert_eq!(
        actual,
        vec![
            Tile {
                id: crate::test_pane(41),
                ..expected[0]
            },
            Tile {
                id: crate::test_pane(42),
                ..expected[1]
            }
        ]
    );
    assert_eq!(target.focused(), Some(crate::test_pane(41)));
}

#[test]
fn minimizing_preserves_the_split_tree_and_restores_the_floating_position() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let first = layout.add(&mut pane_ids);
    let second = layout.add(&mut pane_ids);
    layout.toggle_floating(1000, 800);
    let visible = layout.display_tiles(1000, 800);

    assert!(layout.edit_floating(FloatingEdit::Minimize { pane: second }));
    assert_eq!(layout.focused(), Some(first));
    assert_eq!(layout.display_tiles(1000, 800).len(), 1);
    assert_eq!(layout.last_minimized(), Some(second));

    layout.focus_pane(second);
    assert_eq!(layout.last_minimized(), None);
    assert_eq!(layout.display_tiles(1000, 800), visible);
}

#[test]
fn shared_floating_state_applies_to_local_pane_ids_and_keeps_focus_visible() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let docked = layout.add(&mut pane_ids);
    let lower = layout.add(&mut pane_ids);
    let upper = layout.add(&mut pane_ids);
    let panes = [docked, upper, lower];

    let bounds = FloatingBounds {
        x: 80,
        y: 90,
        width: 500,
        height: 400,
    };
    let mut floating = [
        FloatingPane {
            splits: Vec::new(),
            pane: 2,
            bounds,
            minimized: false,
        },
        FloatingPane {
            splits: Vec::new(),
            pane: 1,
            bounds,
            minimized: true,
        },
    ];

    assert!(layout.apply_shared_floating(&floating, &panes));
    assert_eq!(layout.focused(), Some(docked));
    assert_eq!(layout.last_minimized(), Some(upper));

    let tiles = layout.display_tiles(1000, 800);
    assert_eq!(
        tiles.iter().map(|tile| tile.id).collect::<Vec<_>>(),
        [docked, lower]
    );
    assert_eq!(tiles[1].floating_bounds(), bounds);

    floating[1].minimized = false;
    floating.swap(0, 1);
    assert!(layout.apply_shared_floating(&floating, &panes));

    let tiles = layout.display_tiles(1000, 800);
    assert_eq!(
        tiles.iter().map(|tile| tile.id).collect::<Vec<_>>(),
        [docked, upper, lower]
    );
    assert_eq!(layout.share_floating(&panes), floating);
    assert_eq!(layout.focused(), Some(docked));
}

#[test]
fn focus_and_resize_preserve_the_tree() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut l = Layout::new();
    let a = l.add(&mut pane_ids);
    let b = l.add(&mut pane_ids);

    l.prefer_split(SplitAxis::Vertical);
    let c = l.add(&mut pane_ids);
    assert_eq!(
        l.tile(c, 1000, 600).unwrap(),
        Tile {
            id: c,
            x: 500,
            y: 300,
            width: 500,
            height: 300
        }
    );

    let next = l
        .navigation_target(
            Navigation::Direction(Direction::Up),
            PaneBounds::new(1000, 600),
        )
        .unwrap();
    l.focus_pane(next);
    assert_eq!(l.focused(), Some(b));

    let divider = l.layers(PaneBounds::new(1000, 600), None, None)[0].dividers[1];
    assert_eq!(
        l.resize_divider(divider, 330).map(SplitRatio::percent),
        Some(55)
    );
    assert_eq!(l.tile(b, 1000, 600).unwrap().height, 330);

    assert!(l.tile(a, 400, 800).is_none());
    assert_eq!(l.tile(b, 400, 800).unwrap().width, 400);

    let visible = |layout: &Layout| [a, b, c].map(|pane| layout.tile(pane, 1000, 600));
    let resized = visible(&l);

    l.toggle_zoom();
    let next = l
        .navigation_target(Navigation::Cycle(Cycle::Next), PaneBounds::new(1000, 600))
        .unwrap();
    l.focus_pane(next);
    assert_eq!(l.tile(c, 1000, 600).unwrap().width, 1000);

    l.toggle_zoom();
    assert_eq!(l.focused(), Some(c));
    assert_eq!(visible(&l), resized);
}

#[test]
fn splitting_a_zoomed_pane_reveals_the_new_split() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let first = layout.add(&mut pane_ids);
    layout.add(&mut pane_ids);

    layout.toggle_zoom();
    assert!(layout.tile(first, 1120, 720).is_none());

    let new = layout.add(&mut pane_ids);
    assert!(layout.tile(first, 1120, 720).is_some());
    assert!(layout.tile(new, 1120, 720).is_some());
    assert_eq!(layout.focused(), Some(new));
}

#[test]
fn cycle_panes_in_both_directions_while_zoomed() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let first = layout.add(&mut pane_ids);
    let second = layout.add(&mut pane_ids);
    let last = layout.add(&mut pane_ids);

    layout.toggle_zoom();
    let area = PaneBounds::new(1000, 600);
    for (step, expected) in [
        (Cycle::Next, first),
        (Cycle::Previous, last),
        (Cycle::Previous, second),
    ] {
        let next = layout.navigation_target(Navigation::Cycle(step), area);
        assert_eq!(next, Some(expected));
        layout.focus_pane(expected);
        assert!(layout.zoomed());
    }
}

#[test]
fn removing_the_last_pane_clears_focus_zoom_and_navigation() {
    let mut ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let closed = layout.add(&mut ids);
    layout.toggle_zoom();

    layout.retain(|_| false);
    layout.focus_pane(closed);
    assert!(!layout.sync_focus(closed, true));
    assert!(layout.focused().is_none());
    assert!(!layout.zoomed());
    assert!(layout.floating_toggle(400, 600).is_none());
    assert_eq!(layout.display_tiles(400, 600), []);
    assert_eq!(
        layout.navigation_target(Navigation::Cycle(Cycle::Next), PaneBounds::new(400, 600)),
        None
    );

    let reopened = layout.add(&mut ids);
    layout.focus_visible_pane(closed);
    assert_ne!(reopened, closed);
    assert_eq!(layout.focused(), Some(reopened));
    assert!(!layout.zoomed());
}

#[test]
fn minimizing_after_pane_movement_keeps_the_original_docked_focus_order() {
    let mut ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let first = layout.add(&mut ids);
    let second = layout.add(&mut ids);
    let floating = layout.add(&mut ids);
    assert!(layout.toggle_floating(1000, 800));

    assert_eq!(
        layout.place(first, second, PanePlacement::Swap, AnchorOnly),
        Some(PanePlacement::Swap)
    );
    assert_eq!(layout.display_tiles(1000, 800)[0].id, second);

    assert!(layout.edit_floating(FloatingEdit::Minimize { pane: floating }));
    assert_eq!(layout.focused(), Some(first));
}
