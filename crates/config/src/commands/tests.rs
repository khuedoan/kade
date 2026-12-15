use super::{Builtin, Direction, Invocation, Origin, SplitDirection, SplitStep, binding_label};
use std::collections::BTreeSet;

#[test]
fn command_ids_round_trip_without_menu_labels() {
    let mut ids = BTreeSet::new();
    for &action in Builtin::ALL {
        let id = action.invocation();
        assert!(ids.insert(id));
        assert!(
            action
                .id()
                .bytes()
                .all(|b| b.is_ascii_lowercase() || matches!(b, b'_' | b'.'))
        );
        assert_eq!(Invocation::parse(id), Some(Invocation::Builtin(action)));
        assert_eq!(binding_label(id), action.label());
        assert_eq!(Invocation::parse(action.label()), None);
    }
    assert_eq!(Builtin::NewTab.id(), "window.new");
    assert_eq!(Builtin::ConnectToHost.id(), "host.add");
    assert_eq!(binding_label("host.add"), "Add a machine");
    assert_eq!(binding_label("Deploy"), "Deploy");
}

#[test]
fn layout_arguments_are_typed_and_validate_before_dispatch() {
    for (invocation, action) in [
        ("pane.split best", Builtin::Split(SplitDirection::BestFit)),
        ("pane.focus up", Builtin::Focus(Direction::Up)),
        ("pane.move left", Builtin::Move(Direction::Left)),
        ("pane.resize grow", Builtin::Resize(SplitStep::Grow)),
    ] {
        let command = Invocation::parse(invocation).unwrap();
        assert_eq!(command, Invocation::Builtin(action));
        assert_eq!(command.to_string(), invocation);
        assert!(command.allows(Origin::Client));
    }
    for invalid in [
        "pane.split",
        "pane.split forward",
        "pane.focus best",
        "pane.focus up left",
        "pane.resize left",
        "pane.move  right",
        "pane.move",
        "window.new extra",
        "window.new ",
        "split_pane_right",
    ] {
        assert_eq!(Invocation::parse(invalid), None);
    }
}

#[test]
fn tab_arguments_are_one_based_and_bounded() {
    assert_eq!(
        Invocation::parse("pane.move_to_window 1"),
        Some(Invocation::MoveToWindowAt(0))
    );
    assert_eq!(
        Invocation::parse("window.select 9"),
        Some(Invocation::WindowAt(8))
    );
    for id in [
        "window.select",
        "window.select 0",
        "window.select 10",
        "pane.move_to_window 01",
        "pane.move_to_window 1 ",
    ] {
        assert_eq!(Invocation::parse(id), None);
    }
}
#[test]
fn one_id_never_falls_through_to_a_position_or_a_different_target() {
    let id = "00000000000000000000000000000001";
    for name in ["window.select", "session.select", "block.close"] {
        let invocation = format!("{name} {id}");
        let command = Invocation::parse(&invocation).unwrap();
        assert_eq!(command.to_string(), invocation);
        assert_eq!(command.allows(Origin::Client), name != "block.close");
    }
    for invalid in [
        "session.select 1",
        "block.close 1",
        "window.select 00000000000000000000000000000000",
    ] {
        assert_eq!(Invocation::parse(invalid), None);
    }
}

#[test]
fn absolute_resize_uses_one_valid_edge_and_percentage() {
    for edge in ["left", "right", "up", "down"] {
        for ratio in [1, 10, 25, 50, 75, 90, 99] {
            let invocation = format!("pane.resize {edge} {ratio}");
            let command = Invocation::parse(&invocation).unwrap();
            assert_eq!(command.to_string(), invocation);
            assert!(command.allows(Origin::Client));
        }
    }
    for args in [
        "right 0",
        "left 100",
        "right +40",
        "down 000",
        "left 050",
        "up 50%",
        "bottom 50",
        "grow 50",
        "left  50",
    ] {
        assert_eq!(Invocation::parse(&format!("pane.resize {args}")), None);
    }
}
