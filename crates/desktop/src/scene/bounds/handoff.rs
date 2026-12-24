use super::Workspace;
use gpui::TestAppContext;
use kade_protocol::ProcessRef;

#[gpui::test]
fn pane_handoff_changes_local_focus_without_a_host_edit(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().focus.unwrap();
    desk.split();
    let second = desk.state().focus.unwrap();
    assert_ne!(first, second);

    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let process = app.workspace.panes()[&first].process.unwrap();
            let stale = ProcessRef {
                process: app.workspace.panes()[&second].process.unwrap().process,
                ..process
            };
            let window = app.workspace.catalog().owner(process.block).unwrap().id;
            let before = app.workspace.catalog().tab(window).unwrap().focus;
            assert!(!app.show_handoff_pane(stale, cx));
            assert_eq!(app.workspace.focused_pane(), Some(second));

            assert!(app.show_handoff_pane(process, cx));
            assert_eq!(app.workspace.focused_pane(), Some(first));
            assert_eq!(app.workspace.catalog().tab(window).unwrap().focus, before);
            assert!(!app.workspace.catalog().pending_write(window));
        });
    });
}
