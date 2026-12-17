use super::{EDITOR, OTHER, SHELL, TAB, revision};
use kade_client::host::HostSnapshot;
use kade_client::session::structure::{Focus, Rejection, Reply, Submission};
use kade_client::workspace::Workspace;
use kade_protocol::api::catalog::{FocusRequest, WorkspaceSnapshot};
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::TiledLayout;
use std::sync::Arc;

#[test]
fn a_selection_survives_both_delivery_orders_and_only_applies_in_its_host_generation() {
    let initial = revision("1", 1, 50);
    let editor = initial.catalog.process("editor").unwrap();
    let mut next = WorkspaceSnapshot::clone(&initial);
    next.catalog.version.revision = 2;
    next.windows[0].focus.focused_block_id = editor.block;
    next.windows[0].focus.zoomed_block_id = Some(editor.block);
    next.validate().unwrap();
    let confirmed: Arc<HostSnapshot> = Arc::new(next.into());

    for reply_first in [true, false] {
        let mut tracker = Workspace::default();
        tracker.update(&initial).unwrap();
        let Some(Submission::Send(ready)) = tracker.select(TAB, Focus::Zoom(editor)).unwrap()
        else {
            panic!("expected a focus write")
        };
        let request = ready.request().clone();
        let visible = tracker.visible_tab(TAB).unwrap();
        assert_eq!(visible.focus.zoomed_block_id, Some(editor.block));
        assert_eq!(visible.focused_index(), Some(1));
        let reply = || Ok(confirmed.catalog.version);
        if reply_first {
            tracker
                .complete(Reply::Edited(request.clone(), reply()))
                .unwrap()
                .result
                .unwrap();
            assert!(tracker.pending_write(TAB));
            tracker.update(&confirmed).unwrap();
        } else {
            tracker.update(&confirmed).unwrap();
            assert!(tracker.pending_write(TAB));
            tracker
                .complete(Reply::Edited(request.clone(), reply()))
                .unwrap()
                .result
                .unwrap();
        }
        assert_eq!(tracker.selected_window(TAB, None, None), tracker.tab(TAB));
        assert!(tracker.select(TAB, Focus::Zoom(editor)).unwrap().is_none());
        tracker.update(&revision("2", 0, 50)).unwrap();
        assert!(matches!(
            tracker.select(TAB, Focus::Block(editor)),
            Err(Rejection::TabChanged)
        ));
        assert!(tracker.complete(Reply::Edited(request, reply())).is_none());
    }
}

#[test]
fn selecting_in_another_session_does_not_switch_the_current_session() {
    let initial = revision("1", 1, 50);
    let mut snapshot = WorkspaceSnapshot::clone(&initial);
    let other = "3".repeat(32).parse().unwrap();
    snapshot.catalog.sessions.push(SessionView {
        id: other,
        name: "Work".into(),
    });
    let mut tab = snapshot.windows[0].clone();
    tab.id = OTHER;
    tab.session = Some(other);
    tab.layout.blocks = vec![tab.layout.blocks[1]];
    tab.focus.focused_block_id = tab.layout.blocks[0];
    tab.layout.tree = TiledLayout::Pane { pane: 0 };
    snapshot.catalog.terminals[1].session = Some(other);
    snapshot.windows[0].layout.blocks.truncate(1);
    snapshot.windows[0].layout.tree = tab.layout.tree.clone();
    snapshot.windows.push(tab);
    snapshot.validate().unwrap();
    let mut tracker = Workspace::default();
    tracker.update(&Arc::new(snapshot.into())).unwrap();
    assert_eq!(tracker.selected_window(TAB, None, None).unwrap().id, TAB);
    assert_eq!(
        tracker.selected_window(OTHER, None, None).unwrap().id,
        OTHER
    );
    assert_eq!(
        tracker.selected_window(TAB, Some(other), None).unwrap().id,
        OTHER
    );
    let editor = tracker.live().unwrap().process("editor").unwrap();
    assert!(matches!(
        tracker.select(TAB, Focus::Block(editor)),
        Err(Rejection::TabChanged)
    ));
    assert!(!tracker.pending_write(TAB));
}

#[test]
fn a_host_focus_request_cannot_override_newer_local_or_remote_selections() {
    let initial = revision("1", 1, 50);
    for selected in [SHELL, EDITOR] {
        let mut next = WorkspaceSnapshot::clone(&initial);
        next.catalog.version.revision = 3;
        next.catalog.focus = Some(FocusRequest {
            block_id: EDITOR,
            revision: 2,
        });
        next.windows[0].focus.focused_block_id = selected;
        next.validate().unwrap();
        let latest = Arc::new(HostSnapshot::from(next));
        let mut view = Workspace::default();
        let first = view.update(&initial).unwrap();
        assert!(view.requested_focus(&first, TAB).is_none());
        let change = view.update(&latest).unwrap();
        assert_eq!(
            view.requested_focus(&change, TAB).map(|entry| entry.id),
            (selected == EDITOR).then_some(TAB)
        );
        let mut other = Workspace::default();
        let bootstrap = other
            .update(&Arc::new(HostSnapshot::from(WorkspaceSnapshot::clone(
                &latest,
            ))))
            .unwrap();
        assert!(other.requested_focus(&bootstrap, TAB).is_none());
        assert!(other.requested_focus(&change, TAB).is_none());
        let process = latest.catalog.process("shell").unwrap();
        assert!(view.select(TAB, Focus::Zoom(process)).unwrap().is_some());
        assert!(view.requested_focus(&change, TAB).is_none());
        assert!(view.requested_focus(&change, OTHER).is_none());
        let visible = view.project_window(&latest.windows[0]).unwrap();
        assert_eq!(visible.focus.zoomed_block_id, Some(SHELL));
        view.disconnect();
        assert!(view.requested_focus(&change, TAB).is_none());
    }
}

#[test]
fn focus_cannot_select_a_replaced_or_exited_process() {
    for exited in [false, true] {
        let mut view = Workspace::default();
        view.update(&revision("1", 1, 50)).unwrap();
        let mut process = view.process("editor").unwrap();
        if exited {
            view.exited(process);
        } else {
            process.process = view.process("shell").unwrap().process;
        }
        for selection in [Focus::Block(process), Focus::Zoom(process)] {
            assert!(matches!(
                view.select(TAB, selection),
                Err(Rejection::TabChanged)
            ));
            assert!(!view.pending_write(TAB));
        }
    }
}
