//! Exercise configured input and guard against missing routes and stale paint exceptions.

use super::catalog::{self, Action, Gesture, Reason, Region, Response, Route};
use anyhow::Result;
use kade_config::Config;
use kade_config::commands::Builtin;
use kade_config::key::Modifiers;
use kade_config::shortcuts::KeyMatch;
use std::collections::HashSet;

#[test]
fn each_action_has_distinct_routes_and_an_observable_contract() {
    let cases = catalog::cases();
    let mut routes = HashSet::new();
    for case in &cases {
        assert!(
            !case.name.is_empty() && !case.contract.setup.is_empty(),
            "{case:?}"
        );
        assert!(
            routes.insert((&case.id, case.route)),
            "duplicate case {case:?}"
        );

        let contract = case.contract;
        for change in [contract.response.first(), contract.response.reply()]
            .into_iter()
            .flatten()
        {
            assert!(
                !change.effect.is_empty(),
                "missing visible effect for {case:?}"
            );
            assert!(
                !contract.fixed.contains(&change.region),
                "target marked fixed in {case:?}"
            );
        }
    }

    for &builtin in Builtin::ALL {
        let rows = || {
            cases
                .iter()
                .filter(|case| case.action == Action::Command(builtin))
        };
        let defaults = rows().filter_map(|case| match case.route {
            Route::Shortcut(hint) => Some(hint),
            _ => None,
        });
        assert!(
            defaults.eq(builtin.keys().iter().copied()),
            "missing default shortcut for {builtin:?}"
        );
        assert!(
            rows().any(|case| case.route == Route::Binding),
            "missing binding for {builtin:?}"
        );
        assert_eq!(
            rows().any(|case| case.route == Route::Palette),
            builtin != Builtin::OpenCommandPalette,
            "{builtin:?}"
        );
    }

    for &gesture in Gesture::ALL {
        assert!(
            cases
                .iter()
                .any(|case| case.action == Action::Direct(gesture)),
            "no input path for {gesture:?}"
        );
    }
}

#[test]
fn the_directory_picker_uses_the_platforms_visible_controls() {
    let routes: Vec<_> = catalog::cases()
        .into_iter()
        .filter(|case| case.action == Action::Command(Builtin::GoToDirectory))
        .map(|case| case.route)
        .collect();

    assert!(routes.contains(&Route::Palette));
    assert_eq!(routes.contains(&Route::MenuBar), cfg!(target_os = "macos"));
    assert!(!routes.contains(&Route::Toolbar));
}

#[test]
fn compact_controls_and_sidebar_choices_keep_their_input_paths() {
    use Action::{Command, Direct};

    let cases = catalog::cases();
    let check = |action, route, region| {
        let case = cases
            .iter()
            .find(|case| case.action == action && case.route == route)
            .unwrap_or_else(|| panic!("missing {action:?} via {route:?}"));
        let effect = case.contract.response.first().expect("visible feedback");
        assert_eq!(effect.region, region, "{action:?} via {route:?}");
    };

    check(Command(Builtin::SwitchTab), Route::Toolbar, Region::Palette);
    check(
        Direct(Gesture::CompactTabMenu),
        Route::Pointer,
        Region::Palette,
    );
    check(Command(Builtin::FindPane), Route::PaneRail, Region::Palette);
    check(Command(Builtin::NewTerminal), Route::PaneRail, Region::Grid);
    for step in [Builtin::NextTab, Builtin::PreviousTab] {
        check(Command(step), Route::Drag, Region::Tabs);
    }

    for route in [Route::Pointer, Route::Accessibility] {
        check(Direct(Gesture::RailSelect), route, Region::Grid);
        check(Direct(Gesture::HostOptions), route, Region::Palette);
    }
    for route in [Route::Pointer, Route::Keyboard, Route::Accessibility] {
        for host in [
            Gesture::HostOnly,
            Gesture::HostMembership,
            Gesture::HostsAll,
            Gesture::HostsOnline,
        ] {
            check(Direct(host), route, Region::Sidebar);
        }
        for group in [
            Gesture::ActivityIdle,
            Gesture::ActivitySession,
            Gesture::ActivityPriority,
        ] {
            check(Direct(group), route, Region::Activity);
        }
    }
}

#[test]
fn opening_a_file_pane_can_move_the_grid_but_scrolling_cannot() {
    use super::catalog::Motion;

    let cases = catalog::cases();
    let contract = |gesture, route| {
        cases
            .iter()
            .find(|case| case.action == Action::Direct(gesture) && case.route == route)
            .unwrap_or_else(|| panic!("missing {gesture:?} via {route:?}"))
            .contract
    };

    for route in [Route::Pointer, Route::Accessibility] {
        for action in [Gesture::FilePaneOpen, Gesture::FilePaneClose] {
            let change = contract(action, route);
            assert_eq!(change.motion, Motion::Layout);
            assert_eq!(change.response.first().unwrap().region, Region::Grid);
        }
    }
    let moved = contract(Gesture::FilePaneMove, Route::Drag);
    assert_eq!(moved.motion, Motion::Drag);
    for route in [Route::Pointer, Route::Keyboard, Route::Touch] {
        let scrolling = contract(Gesture::FilePaneScroll, route);
        assert_eq!(scrolling.motion, Motion::Scroll);
        assert!(scrolling.fixed.contains(&Region::Grid));
    }
    assert!(
        contract(Gesture::PreviewClose, Route::Keyboard)
            .fixed
            .contains(&Region::Grid)
    );
}

#[test]
fn the_focus_toolbar_can_only_exit_focus_mode() {
    let cases = catalog::cases();
    let focus = |route| {
        cases
            .iter()
            .find(|case| {
                case.action == Action::Command(Builtin::ToggleFocusMode) && case.route == route
            })
            .expect("Focus Mode route")
            .contract
    };

    let exit = focus(Route::Toolbar);
    let enter = focus(Route::Binding);
    assert_ne!(exit.setup, enter.setup);
    assert_eq!(
        exit.response.first().unwrap().effect,
        "split layout and sidebar restored"
    );
}

#[test]
fn configured_chords_dispatch_every_named_action() -> Result<()> {
    for case in catalog::cases() {
        let (Action::Command(action), Route::Binding) = (case.action, case.route) else {
            continue;
        };

        let source = r#"return { shortcuts = { bindings = { ["ctrl+space > x"] = command } } }"#
            .replace("command", &serde_json::to_string(action.invocation())?);
        let mut config = Config::parse(&source)?;
        let mut keys = config.take_shortcuts(Builtin::parse, |name| {
            panic!("unexpected custom command {name}")
        })?;
        let first = keys.key("space", Modifiers::CONTROL, false);
        assert!(
            matches!(first, KeyMatch::Pending),
            "prefix failed for {case:?}"
        );

        let complete = keys.key("x", Modifiers::empty(), false);
        assert!(
            matches!(complete, KeyMatch::Run(value) if value == action),
            "wrong command for {case:?}"
        );
        assert!(!keys.waiting(), "stale prefix after {case:?}");
    }

    Ok(())
}

#[test]
fn only_reviewed_inputs_may_skip_local_paint() {
    use Action::{Command, Direct};
    use Reason::{
        CancelledScroll, ClipboardWrite, FutureSplitPreference, KeyRelease, PrivateInput,
        ProgramControlsEcho,
    };

    let mut exceptions = vec![
        (Command(Builtin::CopyBlockId), ClipboardWrite),
        (Command(Builtin::CopyTerminalSelection), ClipboardWrite),
        (Command(Builtin::PasteIntoTerminal), ProgramControlsEcho),
        (
            Command(Builtin::PreferSideBySideSplits),
            FutureSplitPreference,
        ),
        (Command(Builtin::PreferStackedSplits), FutureSplitPreference),
        (Direct(Gesture::Type), ProgramControlsEcho),
        (Direct(Gesture::Repeat), ProgramControlsEcho),
        (Direct(Gesture::ReportMouse), ProgramControlsEcho),
        (Direct(Gesture::ProgramScroll), ProgramControlsEcho),
        (Direct(Gesture::Release), KeyRelease),
        (Direct(Gesture::PrivateInput), PrivateInput),
        (Direct(Gesture::CancelScroll), CancelledScroll),
        (Direct(Gesture::CancelSidebarSwipe), CancelledScroll),
        (Direct(Gesture::CancelTabSwipe), Reason::OffAxisDrag),
    ];
    let reviewed = exceptions.clone();
    for case in catalog::cases() {
        if let Response::NoLocalPaint { reason, .. } = case.contract.response {
            let entry = (case.action, reason);
            assert!(reviewed.contains(&entry), "new paint exception {case:?}");
            assert!(
                !matches!(
                    case.route,
                    Route::Palette | Route::PaneMenu | Route::TabMenu
                ),
                "picker must dismiss for {case:?}"
            );
            exceptions.retain(|item| *item != entry);
        }
    }

    assert!(
        exceptions.is_empty(),
        "obsolete paint exceptions {exceptions:?}"
    );
}
