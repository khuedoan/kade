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
