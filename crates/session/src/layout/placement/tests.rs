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
