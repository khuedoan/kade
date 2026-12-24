use super::{Adjustment, SplitAxis, SplitDrag, keyboard_split};
use crate::components::navigation;
use crate::components::navigation::PaneBounds;
use crate::layout::Layout;
use gpui::AccessibleAction::{Decrement, Increment, SetValue};
use gpui::accesskit::ActionData::{NumericValue, Value};
use gpui::{Modifiers, MouseUpEvent, Pixels, Point, Size, point, px, size};
use kade_client::PaneId;
use kade_config::commands::Direction;
use kade_config::commands::SplitStep::{self, Grow, Shrink};
use kade_protocol::api::window::SplitPolicy::AutoBalance;
use kade_protocol::api::window::{PanePercent, SplitRatio, SplitTree};

fn mouse_up(position: Point<Pixels>) -> MouseUpEvent {
    MouseUpEvent {
        position,
        click_count: 1,
        ..MouseUpEvent::default()
    }
}

#[test]
fn accessible_divider_uses_five_percent_steps_and_the_same_drag_limits() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    layout.add(&mut pane_ids);
    layout.add(&mut pane_ids);
    let divider = layout.layers(PaneBounds::new(880, 600), None, None)[0].dividers[0];
    let drag = SplitDrag::new(divider, Point::default(), 150, 160);

    assert_eq!(drag.accessible_offset(Increment, None), Some(484));
    assert_eq!(drag.accessible_offset(Decrement, None), Some(396));

    let set = |data| drag.accessible_offset(SetValue, Some(&data));
    assert_eq!(set(NumericValue(0.55)), Some(484));
    assert_eq!(set(Value("0.55".into())), Some(484));
    assert_eq!(set(NumericValue(0.)), Some(150));
    assert_eq!(set(NumericValue(1.)), Some(720));
    assert_eq!(set(NumericValue(f64::NAN)), None);
}

#[test]
fn a_split_smaller_than_two_prompts_can_still_move() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    layout.add(&mut pane_ids);
    layout.add(&mut pane_ids);
    let divider = layout.layers(PaneBounds::new(240, 500), None, None)[0].dividers[0];
    let drag = SplitDrag::new(divider, point(px(120.), px(70.)), 150, 160);

    assert_eq!(drag.position(point(px(135.), px(70.))), 135);
    assert_eq!(drag.position(point(px(-10.), px(70.))), 24);
    assert_eq!(drag.position(point(px(260.), px(70.))), 216);
    assert_eq!(drag.position(point(px(f32::MAX), px(70.))), 216);
    assert_eq!(drag.position(point(px(f32::MIN), px(70.))), 24);
}

fn outer_drag(
    layout: &Layout,
    bounds: PaneBounds,
    minimum: impl Fn(PaneId) -> Size<i32>,
) -> SplitDrag {
    let layer = layout.layers(bounds, None, None).remove(0);
    super::split_drags(layer.dividers, minimum)
        .next()
        .expect("a split has an outer divider")
}

fn resize(layout: &mut Layout, drag: SplitDrag, offset: i32) {
    layout.resize_divider(drag.divider, offset).unwrap();
}

fn step(layout: &mut Layout, bounds: PaneBounds, direction: SplitStep) {
    if let Some((drag, offset)) =
        keyboard_split(layout, bounds, Adjustment::Step(direction), |_| {
            size(150, 100)
        })
        && offset != drag.divider.offset
    {
        resize(layout, drag, offset);
    }
}

#[test]
fn keyboard_steps_keep_the_same_nested_limits_as_pointer_and_accessibility() {
    let bounds = PaneBounds::new(880, 670);

    for axis in [SplitAxis::Horizontal, SplitAxis::Vertical] {
        let mut layout = Layout::new();
        for id in (1..=3).map(crate::test_pane) {
            layout.insert_pane(id, axis, AutoBalance);
        }

        layout.focus_pane(crate::test_pane(1));
        let drag = outer_drag(&layout, bounds, |_| size(150, 100));
        let first =
            keyboard_split(&layout, bounds, Adjustment::Step(Grow), |_| size(150, 100)).unwrap();
        assert_eq!(first.1, drag.accessible_offset(Increment, None).unwrap());

        for (direction, offset) in [(Grow, drag.limits.1), (Shrink, drag.limits.0)] {
            for _ in 0..20 {
                step(&mut layout, bounds, direction);
            }

            let outer = outer_drag(&layout, bounds, |_| size(150, 100));
            assert_eq!(outer.offset, offset);
            assert!(
                layout.layers(bounds, None, None)[0]
                    .tiles
                    .iter()
                    .all(|tile| tile.width >= 150 && tile.height >= 100)
            );
        }
    }
}

#[test]
fn keyboard_steps_use_the_inner_divider_and_its_exact_position() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    layout.add(&mut pane_ids);
    layout.add(&mut pane_ids);
    layout.add_pane_along(crate::test_pane(3), SplitAxis::Vertical);
    let bounds = PaneBounds::new(1000, 777);
    let inner = layout.layers(bounds, None, None)[0].dividers[1];
    layout.resize_divider(inner, 313).unwrap();

    layout.focus_pane(crate::test_pane(2));
    step(&mut layout, bounds, Grow);
    let layer = &layout.layers(bounds, None, None)[0];
    assert_eq!(layer.dividers[0].offset, 500);
    assert_eq!(layer.dividers[1].offset, 352);

    layout.focus_pane(crate::test_pane(3));
    layout.toggle_zoom();
    step(&mut layout, bounds, Grow);
    assert!(layout.zoomed());
    layout.toggle_zoom();
    assert_eq!(layout.layers(bounds, None, None)[0].dividers[1].offset, 313);
}

#[test]
fn keyboard_resize_starts_at_the_visible_divider_when_a_column_floats() {
    let mut layout = Layout::new();
    for id in (1..=3).map(crate::test_pane) {
        layout.insert_pane(id, SplitAxis::Horizontal, AutoBalance);
    }

    layout.toggle_floating(1500, 900);
    step(&mut layout, PaneBounds::new(1500, 900), Grow);
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 750);

    layout.focus_pane(crate::test_pane(1));
    step(&mut layout, PaneBounds::new(1500, 900), Grow);
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 825);

    layout.focus_pane(crate::test_pane(2));
    step(&mut layout, PaneBounds::new(1500, 900), Grow);
    assert_eq!(layout.display_tiles(1500, 900)[0].width, 750);
}

#[test]
fn resize_skips_a_hidden_split_between_floating_groups() {
    let mut pane_ids = kade_client::PaneIds::new();
    let mut layout = Layout::new();
    let docked = layout.add(&mut pane_ids);
    let first = layout.add(&mut pane_ids);
    layout.toggle_floating(1000, 800);
    let second = layout.add(&mut pane_ids);
    assert!(layout.place_split(first, None));
    let other = layout.add(&mut pane_ids);
    layout.toggle_floating(1000, 800);
    layout.focus_pane(second);

    let tile = |layout: &Layout, id| layout.tile(id, 1000, 800).unwrap();
    let before = tile(&layout, second);
    let unchanged = (tile(&layout, docked), tile(&layout, other));

    step(&mut layout, PaneBounds::new(1000, 800), Grow);
    assert!(tile(&layout, second).width > before.width);
    assert_eq!((tile(&layout, docked), tile(&layout, other)), unchanged);

    let divider = layout
        .layers(PaneBounds::new(1000, 800), None, None)
        .into_iter()
        .find(|layer| layer.tiles.iter().any(|tile| tile.id == first))
        .unwrap()
        .dividers[0];
    assert_eq!(
        (divider.first, divider.second, divider.offset),
        (first, second, divider.span() * 45 / 100)
    );

    for _ in 0..12 {
        step(&mut layout, PaneBounds::new(1000, 800), Grow);
    }

    assert_eq!(tile(&layout, first).width, 150);
    assert_eq!((tile(&layout, docked), tile(&layout, other)), unchanged);
}
