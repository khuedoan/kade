use super::FloatingBounds;
use crate::layout::{
    MAX_FLOATING_PANES, PanePlacement, SplitAxis, SplitPolicy, TiledLayout, floating,
};

const BOUNDS: FloatingBounds = FloatingBounds {
    x: 12,
    y: 9,
    width: 500,
    height: 320,
};

fn columns(last: u8) -> TiledLayout {
    let mut tree = TiledLayout::Pane { pane: 0 };
    for pane in 1..=last {
        assert!(tree.split(pane - 1, pane, SplitAxis::Horizontal));
    }
    tree
}

#[test]
fn editing_a_member_keeps_the_group_order_and_docked_positions() -> Result<(), super::FloatingError>
{
    let tree = columns(4);
    let mut groups = Vec::new();
    tree.float(&mut groups, 1, BOUNDS)?;
    tree.place_split(&mut groups, 1, 2, None)?;
    tree.place_split(&mut groups, 2, 3, Some(BOUNDS))?;
    tree.place_split(&mut groups, 3, 4, Some(BOUNDS))?;
    let original = groups.clone();

    floating::minimize(&mut groups, 2);
    assert!(groups[0].minimized);
    assert_eq!(groups[1..], original[1..]);

    floating::raise(&mut groups, 2);
    assert_eq!(groups[..2], original[1..]);
    assert_eq!(groups[2], original[0]);
    let raised = groups.clone();

    tree.float(&mut groups, 2, FloatingBounds { x: 200, ..BOUNDS })?;
    tree.place_split(&mut groups, 1, 2, None)?;
    tree.place_split(&mut groups, 99, 2, None).unwrap_err();
    tree.place_split(&mut groups, 1, 99, None).unwrap_err();
    assert_eq!(groups, raised);

    assert!(floating::dock(&mut groups, 2));
    assert_eq!(groups, original[1..]);
    assert!(floating::bounds_mut(&mut groups, 1).is_none());
    assert!(!floating::dock(&mut groups, 1));
    assert_eq!(*tree.layer(&groups, None).unwrap(), columns(2));
    Ok(())
}

#[test]
fn the_floating_limit_blocks_new_members_but_allows_moves_between_groups()
-> Result<(), super::FloatingError> {
    let limit = u8::try_from(MAX_FLOATING_PANES).unwrap();
    let mut tree = columns(limit + 1);
    let mut groups = Vec::new();
    tree.float(&mut groups, 1, BOUNDS)?;
    tree.float(&mut groups, 2, BOUNDS)?;
    for pane in 3..=limit {
        tree.place_split(&mut groups, 2, pane, None)?;
    }
    floating::minimize_all(&mut groups);

    let before = groups.clone();
    tree.float(&mut groups, 0, BOUNDS).unwrap_err();
    tree.place_split(&mut groups, 2, limit + 1, None)
        .unwrap_err();
    assert_eq!(groups, before);

    floating::raise(&mut groups, 1);
    floating::raise(&mut groups, 2);
    assert_eq!(
        tree.place_pane(
            &mut groups,
            1,
            2,
            PanePlacement::Right,
            SplitPolicy::AnchorOnly
        ),
        Some(PanePlacement::Right)
    );
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].pane, 2);
    assert_eq!(groups[0].splits.last(), Some(&1));
    assert_eq!(floating::count(&groups), MAX_FLOATING_PANES);
    Ok(())
}
