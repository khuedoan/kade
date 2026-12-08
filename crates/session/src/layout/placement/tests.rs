use super::{PaneMove, PanePlacement};
use crate::layout::SplitPolicy::{AnchorOnly, AutoBalance};
use crate::layout::{
    FloatingBounds, FloatingPane, LayoutError, SplitAxis, SplitDirection, SplitPlacement,
    SplitRatio, SplitTree, TiledLayout, floating,
};
use std::error::Error;

fn shape(tree: &TiledLayout) -> String {
    match tree {
        SplitTree::Pane { pane } => pane.to_string(),
        SplitTree::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } => {
            let axis = match axis {
                SplitAxis::Horizontal => 'x',
                SplitAxis::Vertical => 'y',
            };
            format!(
                "{axis}{}({},{})",
                ratio.percent(),
                shape(first),
                shape(second)
            )
        }
    }
}

#[test]
fn a_missing_anchor_never_changes_a_nested_split() {
    let mut layout = TiledLayout::Pane { pane: 0 };
    assert!(layout.split(0, 1, SplitAxis::Horizontal));
    assert!(layout.split(1, 2, SplitAxis::Vertical));

    let before = layout.clone();
    for direction in [
        SplitDirection::Left,
        SplitDirection::Right,
        SplitDirection::Down,
        SplitDirection::Up,
    ] {
        let side = direction.placement().expect("explicit side");
        assert!(!layout.insert_split(9, 3, side, AutoBalance));
        assert_eq!(layout, before);
    }
    assert_eq!(SplitDirection::BestFit.placement(), None);
}

#[test]
fn lean_placements() -> Result<(), Box<dyn Error>> {
    let mut original = TiledLayout::Pane { pane: 0 };
    assert!(original.split(0, 1, SplitAxis::Horizontal));
    assert!(original.split(1, 2, SplitAxis::Vertical));
    assert!(original.resize_divider(0, 1, SplitRatio::from_percent(70).unwrap()));
    assert!(original.resize_divider(1, 2, SplitRatio::from_percent(35).unwrap()));

    let actions = [
        PanePlacement::Left,
        PanePlacement::Right,
        PanePlacement::Above,
        PanePlacement::Below,
        PanePlacement::Swap,
    ];

    let cases = include_str!("../../../tests/fixtures/placement.tsv");
    assert_eq!(cases.lines().count(), 96);
    for case in cases.lines() {
        let mut fields = case.split('\t');
        let members: Vec<u8> = serde_json::from_str(fields.next().unwrap())?;
        let minimized = fields.next().unwrap().parse()?;
        let pane = fields.next().unwrap().parse()?;
        let target = fields.next().unwrap().parse()?;

        let mut groups = Vec::new();
        if let Some((&head, splits)) = members.split_first() {
            groups.push(FloatingPane {
                pane: head,
                splits: splits.to_vec(),
                minimized,
                ..group()
            });
        }

        for action in actions {
            let expected = fields.next().unwrap();
            let mut tree = original.clone();
            let mut layers = groups.clone();
            let applied = tree.place_pane(&mut layers, pane, target, action, AnchorOnly);

            assert_eq!(applied.is_some(), expected != "-", "{case} {action:?}");
            if applied.is_none() {
                assert_eq!(tree, original);
                assert_eq!(layers, groups);
                continue;
            }

            assert!(tree.valid_for(3));
            assert!(floating::valid(&layers, 3, |id| tree.contains(id)));
            assert!(layers.len() <= 1);
            let ids: Vec<_> = layers.iter().flat_map(FloatingPane::members).collect();
            assert_eq!(
                format!("{}/{ids:?}", shape(&tree)),
                expected,
                "{case} {action:?}"
            );
            for layer in &layers {
                assert_eq!(layer.bounds, group().bounds);
                assert_eq!(layer.minimized, minimized);
            }
        }
        assert_eq!(fields.next(), None);
    }
    Ok(())
}

fn columns() -> TiledLayout {
    let mut tree = TiledLayout::Pane { pane: 0 };
    assert!(tree.insert_split(0, 1, SplitAxis::Horizontal.into(), AutoBalance));
    assert!(tree.insert_split(1, 2, SplitAxis::Horizontal.into(), AutoBalance));
    tree
}

fn group() -> FloatingPane {
    FloatingPane {
        pane: 1,
        splits: vec![2],
        bounds: FloatingBounds {
            x: 10,
            y: 10,
            width: 400,
            height: 300,
        },
        minimized: false,
    }
}

#[test]
fn moving_siblings_on_the_same_axis_keeps_the_manual_divider() {
    for (axis, before, after) in [
        (
            SplitAxis::Horizontal,
            PanePlacement::Left,
            PanePlacement::Right,
        ),
        (
            SplitAxis::Vertical,
            PanePlacement::Above,
            PanePlacement::Below,
        ),
    ] {
        let mut layout = TiledLayout::Pane { pane: 0 };
        assert!(layout.split(0, 1, axis));
        assert!(layout.resize_divider(0, 1, SplitRatio::from_percent(70).unwrap()));
        let mut expected = layout.clone();
        let mut groups = Vec::new();

        assert_eq!(
            layout.place_pane(&mut groups, 0, 1, before, AutoBalance),
            None
        );
        assert_eq!(layout, expected);

        assert_eq!(
            layout.place_pane(&mut groups, 0, 1, after, AutoBalance),
            Some(PanePlacement::Swap)
        );
        expected.swap_panes(0, 1);
        assert_eq!(layout, expected);
    }
}

#[test]
fn visible_siblings_keep_their_divider_across_hidden_branches() {
    for floating in [false, true] {
        let mut layout = columns();
        assert!(layout.resize_divider(0, 2, SplitRatio::from_percent(70).unwrap()));
        let mut layer = group();
        if floating {
            layer.pane = 0;
        } else {
            layer.splits.clear();
        }
        let mut groups = vec![layer.clone()];
        let mut expected = layout.clone();

        assert_eq!(
            layout.place_pane(&mut groups, 0, 2, PanePlacement::Left, AutoBalance),
            None
        );
        assert_eq!(layout, expected);

        assert_eq!(
            layout.place_pane(&mut groups, 0, 2, PanePlacement::Right, AutoBalance),
            Some(PanePlacement::Swap)
        );
        expected.swap_panes(0, 2);
        assert_eq!(layout, expected);
        assert_eq!(groups, [layer]);
    }
}

#[test]
fn placing_a_pane_preserves_the_other_axis_and_manual_sizes() {
    for (side, axis, leading) in [
        (PanePlacement::Left, SplitAxis::Horizontal, 2),
        (PanePlacement::Right, SplitAxis::Horizontal, 0),
        (PanePlacement::Above, SplitAxis::Vertical, 2),
        (PanePlacement::Below, SplitAxis::Vertical, 0),
    ] {
        let mut layout = columns();
        assert!(layout.resize_divider(0, 1, SplitRatio::from_percent(36).unwrap()));
        assert_eq!(
            layout.place_pane(&mut Vec::new(), 2, 0, side, AutoBalance),
            Some(side)
        );
        assert!(layout.valid_for(3));

        let TiledLayout::Split {
            ratio,
            first,
            second,
            ..
        } = layout
        else {
            unreachable!()
        };
        assert_eq!(ratio.percent(), 36);
        assert_eq!(second.first_pane(), 1);
        assert_eq!(first.first_pane(), leading);
        assert!(
            matches!(*first, TiledLayout::Split { axis: new, ratio: SplitRatio::HALF, .. } if new == axis)
        );
    }
}

#[test]
fn moving_out_of_a_floating_split_promotes_its_remaining_pane() {
    let mut layout = columns();
    let mut groups = vec![group()];

    assert_eq!(
        layout.place_pane(&mut groups, 1, 0, PanePlacement::Left, AutoBalance),
        Some(PanePlacement::Left)
    );
    assert_eq!(groups[0].pane, 2);
    assert_eq!(groups[0].splits, Vec::<u8>::new());
    assert_eq!(groups[0].bounds, group().bounds);

    assert_eq!(
        layout.place_pane(&mut groups, 0, 2, PanePlacement::Below, AutoBalance),
        Some(PanePlacement::Below)
    );
    assert_eq!(groups[0].splits, [0]);
    assert_eq!(
        layout.place_pane(&mut groups, 0, 2, PanePlacement::Swap, AutoBalance),
        Some(PanePlacement::Swap)
    );

    assert_eq!(
        layout.place_pane(&mut groups, 0, 1, PanePlacement::Right, AutoBalance),
        Some(PanePlacement::Right)
    );
    assert_eq!(
        layout.place_pane(&mut groups, 2, 1, PanePlacement::Below, AutoBalance),
        Some(PanePlacement::Below)
    );
    assert_eq!(groups, Vec::<FloatingPane>::new());
    assert!(layout.valid_for(3));
}

#[test]
fn invalid_drops_change_neither_the_tree_nor_the_floating_groups() {
    let mut layout = columns();
    let mut groups = vec![group()];
    for (pane, target, placement) in [
        (0, 0, PanePlacement::Left),
        (1, 12, PanePlacement::Swap),
        (13, 1, PanePlacement::Above),
        (0, 1, PanePlacement::Right),
        (0, 2, PanePlacement::Swap),
    ] {
        assert_eq!(
            layout.place_pane(&mut groups, pane, target, placement, AutoBalance),
            None
        );
    }
    assert_eq!(layout, columns());
    assert_eq!(groups, [group()]);

    groups[0].minimized = true;
    assert_eq!(
        layout.place_pane(&mut groups, 2, 0, PanePlacement::Below, AutoBalance),
        None
    );
    assert_eq!(layout, columns());
}

#[test]
fn a_move_joins_the_anchors_layer_and_keeps_the_requested_fraction() {
    let mut layout = columns();
    let mut groups = vec![group()];
    let ratio = SplitRatio::try_from(0.345_678).unwrap();
    let plan = PaneMove {
        pane: 3,
        anchor: 2.into(),
        placement: SplitPlacement::Before(SplitAxis::Vertical),
        ratio: Some(ratio),
    };
    plan.apply(&mut layout, &mut groups, AutoBalance).unwrap();
    assert!(layout.valid_for(4));
    assert_eq!(groups[0].splits, [2, 3]);
    let layer = layout.layer(&groups, Some(0)).unwrap();
    assert_eq!(shape(&layer), "x50(1,y35(3,2))");
    let TiledLayout::Split { second, .. } = layer.as_ref() else {
        panic!("missing floating split");
    };
    assert_eq!(second.split_ratio(), Some((345_678, 1_000_000)));
    let placed = layout.clone();
    plan.apply(&mut layout, &mut groups, AutoBalance).unwrap();
    assert_eq!(layout, placed);
    assert_eq!(groups[0].splits, [2, 3]);

    let dock = PaneMove {
        anchor: 0.into(),
        ..plan
    };
    dock.apply(&mut layout, &mut groups, AutoBalance).unwrap();
    assert_eq!(groups, [group()]);
    assert_eq!(shape(&layout.layer(&groups, None).unwrap()), "y35(3,0)");
}
