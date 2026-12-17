use super::{Workspace, revision};
use kade_client::PaneId;
use kade_client::session::demand::{Request, Retention, ViewTerminal};
use kade_client::terminal::ScreenStatus::{
    self as Status, Backpressure, Closed, Connecting, Disconnected, Dormant, Live,
};
use kade_client::terminal::viewer;
use kade_protocol::ProcessRef;
use kade_protocol::terminal::Input;
use std::iter;

fn view() -> Workspace {
    let mut view = Workspace::default();
    view.update(&revision("1", 1, 50))
        .expect("first host revision");
    view
}

const fn release<'a>(
    pane: PaneId,
    process: Option<ProcessRef>,
    status: &'a Status,
    input: Option<&'a viewer::InputSender>,
    restoring: bool,
) -> Retention<'a> {
    Retention {
        pane,
        process,
        status,
        input,
        restoring,
    }
}

fn plan(
    view: &Workspace,
    name: &str,
    process: Option<ProcessRef>,
    status: &Status,
    request: Request,
) -> Option<viewer::ViewerPlan> {
    view.viewer_plan(
        ViewTerminal {
            name,
            process,
            status,
        },
        request,
    )
}

#[test]
fn views_release_independently_and_keep_unconfirmed_first_input() {
    let mut primary = view();
    let mut secondary = view();
    assert!(primary.show_viewers((1..=2).map(crate::test_pane)));
    assert!(secondary.show_viewers((1..=3).map(crate::test_pane)));
    let process = revision("1", 1, 50).catalog.process("shell");
    assert!(primary.show_viewers(iter::empty()));
    assert!(primary.release_viewer(release(crate::test_pane(1), process, &Live, None, false)));
    assert!(!secondary.release_viewer(release(crate::test_pane(1), process, &Live, None, false)));
    assert!(!primary.release_viewer(release(crate::test_pane(1), None, &Connecting, None, false)));
    assert!(!primary.release_viewer(release(crate::test_pane(1), process, &Dormant, None, false)));

    let (mut input, _driver) = viewer::channel(crate::test_pane(1));
    input.try_send(Input::UserBytes(vec![b'a'])).unwrap();
    assert!(!primary.release_viewer(release(
        crate::test_pane(1),
        process,
        &Connecting,
        Some(&input),
        false
    )));
    assert!(input.interrupt());
    assert!(primary.release_viewer(release(
        crate::test_pane(1),
        process,
        &Connecting,
        Some(&input),
        false
    )));
}

#[test]
fn a_replacement_stream_must_be_for_the_same_block_on_a_new_run() {
    let mut engine = Workspace::default();
    engine.update(&revision("1", 1, 50)).unwrap();
    let previous = engine.process("shell").unwrap();
    let watch = |engine: &Workspace, name, request| {
        plan(engine, name, Some(previous), &Disconnected, request)
    };
    assert!(watch(&engine, "shell", Request::Disconnected).is_none());
    let retry = watch(&engine, "shell", Request::Retry).unwrap();
    assert_eq!(retry.process(), Some(previous));
    engine.update(&revision("2", 1, 50)).unwrap();
    assert!(watch(&engine, "editor", Request::Disconnected).is_none());
    let restart = watch(&engine, "shell", Request::Disconnected).unwrap();
    assert_eq!(restart.process(), engine.process("shell"));
}

#[test]
fn replacing_a_process_in_the_same_host_run_invalidates_its_viewer_and_pending_input() {
    use super::{TAB, WorkspaceSnapshot};
    use kade_client::terminal::Restore;
    use kade_client::workspace::BlockChange;
    use std::sync::Arc;

    let mut engine = Workspace::default();
    engine.update(&revision("1", 1, 50)).unwrap();
    let previous = engine.process("shell").unwrap();
    let mut next = WorkspaceSnapshot::clone(&revision("1", 2, 50));
    next.catalog.terminals[0].process_id = "7".repeat(32).parse().unwrap();
    next.validate().unwrap();
    let update = engine.update(&Arc::new(next.into())).unwrap();
    assert!(matches!(
        update.block("shell", Some(previous), || false),
        BlockChange::Removed
    ));
    for request in [Request::Retry, Request::Resume, Request::Disconnected] {
        assert!(plan(&engine, "shell", Some(previous), &Disconnected, request).is_none());
    }
    let screens = iter::once(Some(&Live));
    assert_eq!(
        engine.restore(TAB, None, Some(previous), true, screens),
        Restore::Cancel
    );
    let reopened = plan(&engine, "shell", None, &Dormant, Request::Focus).unwrap();
    assert_eq!(reopened.process(), engine.process("shell"));
    assert_ne!(reopened.process(), Some(previous));
}

#[test]
fn drawing_cannot_open_a_second_stream_or_wake_a_cached_host() {
    let mut engine = Workspace::default();
    engine.update(&revision("1", 1, 50)).unwrap();
    let watch = |engine: &Workspace, status, request| plan(engine, "shell", None, status, request);
    assert!(watch(&engine, &Dormant, Request::Focus).is_some());
    assert!(watch(&engine, &Dormant, Request::Show).is_some());
    assert!(watch(&engine, &Live, Request::Focus).is_none());
    assert!(watch(&engine, &Connecting, Request::Show).is_none());
    let closed = Closed("exited".into());
    assert!(watch(&engine, &closed, Request::Retry).is_none());
    engine.disconnect();
    assert!(watch(&engine, &Dormant, Request::Show).is_none());
    assert!(watch(&engine, &closed, Request::Resume).is_none());
}

fn screen(state: &str) -> Status {
    match state {
        "dormant" => Dormant,
        "connecting" => Connecting,
        "live" => Live,
        "busy" => Backpressure,
        "disconnected" => Disconnected,
        "closed" => Closed("exit".into()),
        _ => panic!("invalid screen {state}"),
    }
}

#[test]
fn lean_demand() {
    for trace in include_str!("../fixtures/demand.tsv").lines() {
        let fields = trace.split('\t').collect::<Vec<_>>();
        match fields.as_slice() {
            ["show", sequence, mask] => {
                let mut demand = view();
                for step in sequence.split(',') {
                    let panes = step
                        .chars()
                        .filter_map(|c| c.to_digit(10))
                        .map(|digit| crate::test_pane(usize::try_from(digit).unwrap() + 1));
                    let _changed = demand.show_viewers(panes);
                }
                let retained = (0..6)
                    .map(|id| {
                        if demand.retains_viewer(crate::test_pane(id + 1)) {
                            '1'
                        } else {
                            '0'
                        }
                    })
                    .collect::<String>();
                assert_eq!(&retained, mask, "{trace}");
            }
            [
                "release",
                state,
                retained,
                restoring,
                known,
                queued,
                expected,
            ] => {
                let status = screen(state);
                let mut demand = view();
                if retained.parse().unwrap() {
                    assert!(demand.show_viewers(iter::once(crate::test_pane(1))));
                }
                let (mut input, _driver) = viewer::channel(crate::test_pane(1));
                if queued.parse().unwrap() {
                    input.try_send(Input::UserBytes(vec![b'a'])).unwrap();
                }
                let process = known
                    .parse::<bool>()
                    .unwrap()
                    .then(|| revision("1", 1, 50).catalog.process("shell").unwrap());
                let released = demand.release_viewer(release(
                    crate::test_pane(1),
                    process,
                    &status,
                    Some(&input),
                    restoring.parse().unwrap(),
                ));
                assert_eq!(released, expected.parse::<bool>().unwrap(), "{trace}");
            }
            ["wake", state, same_block, same_run, same_process, expected] => {
                let engine = view();
                let current = engine.process("shell").unwrap();
                let other = revision("2", 1, 50).catalog.process("editor").unwrap();
                let previous = ProcessRef {
                    block: if *same_block == "true" {
                        current.block
                    } else {
                        other.block
                    },
                    boot: if *same_run == "true" {
                        current.boot
                    } else {
                        other.boot
                    },
                    process: if *same_process == "true" {
                        current.process
                    } else {
                        other.process
                    },
                };
                for request in [Request::Focus, Request::Show] {
                    let watch = plan(&engine, "shell", Some(previous), &screen(state), request);
                    let target = expected.parse::<bool>().unwrap().then_some(current);
                    assert_eq!(
                        watch.and_then(|plan| plan.process()),
                        target,
                        "{trace} {request:?}"
                    );
                }
            }
            _ => panic!("invalid trace {trace}"),
        }
    }
}

#[test]
fn visiting_every_tab_does_not_keep_every_shell_attached() {
    let mut view = view();
    for number in 1..=256 {
        let id = crate::test_pane(number);
        assert!(view.show_viewers([id]));
        assert!(!view.show_viewers([id]));
        assert_eq!(view.visible_viewers(), &[id]);
        for previous in 1..=number {
            assert_eq!(
                view.retains_viewer(crate::test_pane(previous)),
                number - previous <= 4
            );
        }
    }

    assert!(view.show_viewers([crate::test_pane(252)]));
    assert!(view.show_viewers([crate::test_pane(257)]));
    assert!(view.retains_viewer(crate::test_pane(252)));
    assert!(!view.retains_viewer(crate::test_pane(253)));
    assert!(view.show_viewers([]));
    assert_eq!(view.visible_viewers(), &[]);
    assert!((1..=257).all(|pane| !view.retains_viewer(crate::test_pane(pane))));
}

#[test]
fn a_visible_split_never_counts_against_the_recent_budget() {
    let mut view = view();
    assert!(view.show_viewers((1..=32).map(crate::test_pane)));
    for id in 33..60 {
        assert!(view.show_viewers((1..=32).chain([id]).map(crate::test_pane)));
        assert!((1..=32).all(|pane| view.retains_viewer(crate::test_pane(pane))));
    }
    assert!(view.show_viewers([crate::test_pane(1)]));
    assert!(view.retains_viewer(crate::test_pane(1)));
    assert!((30..=32).all(|pane| view.retains_viewer(crate::test_pane(pane))));
    assert!(view.retains_viewer(crate::test_pane(59)));
    assert!(!view.retains_viewer(crate::test_pane(29)));
}
