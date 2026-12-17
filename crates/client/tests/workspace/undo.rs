use super::{HostSnapshot, OTHER, TAB, Workspace, WorkspaceSnapshot, revision};
use kade_client::Error;
use kade_client::api::close_id;
use kade_client::workspace::close::{CloseEvent, UndoTarget};
use kade_protocol::WindowId;
use kade_protocol::api::catalog::{CatalogVersion, RestoreReceipt};
use kade_protocol::api::window::TiledLayout;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn receipt(snapshot: &HostSnapshot) -> RestoreReceipt {
    RestoreReceipt {
        version: snapshot.catalog.version,
        windows: snapshot.windows.clone(),
    }
}

fn closed(rev: u64) -> Arc<HostSnapshot> {
    Arc::new(
        WorkspaceSnapshot {
            catalog: revision("1", rev, 50).catalog.clone(),
            windows: Vec::new(),
        }
        .into(),
    )
}

fn close(host: &Workspace, id: WindowId, name: &str, revision: u64, expires: Instant) {
    let epoch = host
        .workspace()
        .expect("connected before close")
        .catalog
        .version
        .epoch;
    let event = CloseEvent {
        target: UndoTarget::Tabs {
            close: close_id(),
            focus: vec![(id, super::SHELL)],
        },
        name: name.into(),
        version: CatalogVersion { epoch, revision },
        expires: Some(expires),
    };
    host.complete_close(epoch, Ok(event), Instant::now())
        .expect("same host")
        .expect("accepted close");
}

#[test]
fn undo_needs_both_the_reply_and_the_catalog_and_survives_a_reconnect() {
    for reply_first in [true, false] {
        let mut host = Workspace::default();
        let now = Instant::now();
        host.update(&revision("1", 1, 50)).unwrap();
        if !reply_first {
            host.update(&closed(2)).unwrap();
            assert!(host.begin_undo(now).is_none());
            host.disconnect();
        }
        close(&host, TAB, "shell", 2, now + Duration::from_secs(60));
        assert!(host.begin_undo(now).is_none());
        host.update(&closed(2)).unwrap();
        assert_eq!(host.undo_label(now).as_deref(), Some("shell"));
        assert_eq!(host.undo_label(now + Duration::from_secs(60)), None);
        host.update(&revision("1", 3, 50)).unwrap();
        assert!(
            host.begin_undo(now).is_none(),
            "another viewer restored the tab"
        );
    }
}

#[test]
fn equal_ids_on_two_hosts_and_retries_have_independent_replies() {
    let now = Instant::now();
    let mut left = Workspace::default();
    let mut right = Workspace::default();
    let snapshot = closed(2);
    for host in [&mut left, &mut right] {
        host.update(&closed(2)).unwrap();
        close(host, TAB, "shell", 2, now + Duration::from_secs(60));
    }
    let a = left.begin_undo(now).unwrap();
    let b = right.begin_undo(now).unwrap();
    assert!(left.begin_undo(now).is_none());
    assert!(
        left.complete_undo(&b, Ok(receipt(&revision("1", 3, 50))), now)
            .is_none()
    );
    let refusal = || Err(Error::UnexpectedReply);
    left.complete_undo(&a, refusal(), now).unwrap().unwrap_err();
    let retry = left.begin_undo(now).unwrap();
    assert!(left.complete_undo(&a, refusal(), now).is_none());
    left.complete_undo(&retry, Ok(receipt(&revision("1", 3, 50))), now)
        .unwrap()
        .unwrap();
    assert!(left.undo_label(now).is_none());

    right.update(&revision("2", 1, 50)).unwrap();
    assert!(right.complete_undo(&b, refusal(), now).is_none());
    assert!(
        right
            .complete_close(
                snapshot.catalog.version.epoch,
                Err(Error::UnexpectedReply),
                now
            )
            .is_none()
    );
    assert!(right.undo_label(now).is_none());
}

#[test]
fn late_replies_and_a_failed_retry_keep_the_original_order_and_deadline() {
    let mut host = Workspace::default();
    host.update(&closed(3)).unwrap();
    let now = Instant::now();
    let deadline = now + Duration::from_secs(30);
    close(&host, TAB, "new", 3, deadline);
    close(&host, OTHER, "old", 2, now + Duration::from_secs(60));
    assert_eq!(host.undo_label(now).as_deref(), Some("new"));
    let request = host.begin_undo(now).unwrap();
    host.disconnect();
    host.complete_undo(&request, Err(Error::UnexpectedReply), now)
        .unwrap()
        .unwrap_err();
    host.update(&closed(3)).unwrap();
    assert_eq!(host.undo_label(now).as_deref(), Some("new"));
    let retry = host.begin_undo(now).unwrap();
    host.complete_undo(&retry, Err(Error::UnexpectedReply), deadline)
        .unwrap()
        .unwrap_err();
    assert_eq!(host.undo_label(deadline).as_deref(), Some("old"));
}

#[test]
fn an_old_window_cannot_receive_input_for_a_restored_block() {
    use kade_client::terminal::{Restore, ScreenStatus};

    let mut host = Workspace::default();
    let restored = revision("1", 2, 50);
    let editor = restored.catalog.process("editor");
    let mut before = WorkspaceSnapshot::clone(&restored);
    before.catalog.version.revision = 1;
    before.windows[0].layout.blocks.truncate(1);
    before.windows[0].layout.tree = TiledLayout::Pane { pane: 0 };
    before.validate().unwrap();
    host.update(&Arc::new(before.into())).unwrap();
    let screens = || [Some(&ScreenStatus::Live)].into_iter();
    assert_eq!(
        host.restore(TAB, None, editor, true, screens()),
        Restore::Wait
    );
    host.update(&restored).unwrap();
    assert_eq!(
        host.restore(OTHER, None, editor, true, screens()),
        Restore::Cancel
    );
    assert_eq!(
        host.restore(TAB, None, editor, false, screens()),
        Restore::Cancel
    );
    assert_eq!(
        host.restore(TAB, None, editor, true, screens()),
        Restore::Show
    );
}

#[test]
fn restored_windows_keep_the_original_focus_even_when_replies_are_reordered() {
    let host = revision("1", 2, 50);
    let mut first = host.tabs()[0].clone();
    let mut second = first.clone();
    first.layout.blocks = vec![super::SHELL];
    second.id = OTHER;
    second.layout.blocks = vec![super::EDITOR];
    let target = UndoTarget::Tabs {
        close: close_id(),
        focus: vec![(TAB, super::SHELL), (OTHER, super::EDITOR)],
    };
    let restored = target.restored(RestoreReceipt {
        version: host.catalog.version,
        windows: vec![second, first],
    });
    let focus = restored
        .windows
        .iter()
        .map(|(tab, name)| (tab.id, *name))
        .collect::<Vec<_>>();
    assert_eq!(
        focus,
        [(TAB, Some(super::SHELL)), (OTHER, Some(super::EDITOR))]
    );
}

#[test]
fn views_of_one_server_share_input_order_and_claim_undo_once() {
    let mut first = Workspace::default();
    let mut second = Workspace::default();
    let current = closed(1);
    first.update(&current).unwrap();
    second.update(&current).unwrap();
    assert!(Arc::ptr_eq(
        first.input_order().unwrap(),
        second.input_order().unwrap()
    ));

    let now = Instant::now();
    close(&first, TAB, "shell", 1, now + Duration::from_secs(60));
    let request = second.begin_undo(now).expect("shared receipt");
    assert!(first.begin_undo(now).is_none());
    drop(request);
    let retry = first.begin_undo(now).expect("released after view closed");
    first
        .complete_undo(&retry, Ok(receipt(&revision("1", 3, 50))), now)
        .unwrap()
        .unwrap();
    assert!(second.undo_label(now).is_none());
}

#[test]
fn restore_uses_the_confirmed_window_once_in_either_order() {
    for reply_first in [true, false] {
        let now = Instant::now();
        let mut host = Workspace::default();
        host.update(&closed(1)).unwrap();
        close(&host, TAB, "shell", 1, now + Duration::from_secs(60));
        let request = host.begin_undo(now).unwrap();
        let confirmed = revision("1", 2, 50);
        let mut receipt = receipt(&confirmed);
        receipt.windows[0].layout.name = "Earlier".into();
        if !reply_first {
            host.update(&confirmed).unwrap();
        }
        host.complete_undo(&request, Ok(receipt), now)
            .unwrap()
            .unwrap();
        if reply_first {
            assert!(host.take_restored().is_none());
            host.update(&confirmed).unwrap();
        }
        let restored = host.take_restored().unwrap().unwrap();
        assert_eq!(restored.windows[0].0, confirmed.windows[0]);
        assert_eq!(restored.windows[0].1, Some(super::SHELL));
        assert!(host.take_restored().is_none());
    }
}

#[test]
fn a_disconnect_restart_or_canceled_view_drops_pending_placement() {
    for event in ["disconnect", "restart", "cancel"] {
        let now = Instant::now();
        let mut host = Workspace::default();
        host.update(&closed(1)).unwrap();
        close(&host, TAB, "shell", 1, now + Duration::from_secs(60));
        let request = host.begin_undo(now).unwrap();
        let confirmed = revision("1", 2, 50);
        host.complete_undo(&request, Ok(receipt(&confirmed)), now)
            .unwrap()
            .unwrap();
        match event {
            "disconnect" => host.disconnect(),
            "restart" => {
                host.update(&revision("2", 1, 50)).unwrap();
                assert!(host.take_restored().is_none());
                continue;
            }
            _ => assert!(host.discard_restore()),
        }
        host.update(&confirmed).unwrap();
        assert!(host.take_restored().is_none());
    }
}

#[test]
fn a_later_close_supersedes_undo_even_if_the_restore_revision_was_skipped() {
    for reply_first in [true, false] {
        let now = Instant::now();
        let mut host = Workspace::default();
        host.update(&closed(1)).unwrap();
        close(&host, TAB, "shell", 1, now + Duration::from_secs(60));
        let request = host.begin_undo(now).unwrap();
        if !reply_first {
            host.update(&closed(3)).unwrap();
        }
        host.complete_undo(&request, Ok(receipt(&revision("1", 2, 50))), now)
            .unwrap()
            .unwrap();
        if reply_first {
            assert!(host.take_restored().is_none());
            host.update(&closed(3)).unwrap();
        }
        assert!(matches!(
            host.take_restored(),
            Some(Err(Error::RestoreSuperseded))
        ));
        assert!(host.take_restored().is_none());
        close(&host, TAB, "next", 3, now + Duration::from_secs(60));
        assert_eq!(host.undo_label(now).as_deref(), Some("next"));
    }
}

#[test]
fn undo_cannot_redirect_pending_input_when_only_another_block_survives() {
    let now = Instant::now();
    let mut host = Workspace::default();
    host.update(&closed(1)).unwrap();
    close(&host, TAB, "shell", 1, now + Duration::from_secs(60));
    let request = host.begin_undo(now).unwrap();
    let mut snapshot = WorkspaceSnapshot::clone(&revision("1", 2, 50));
    let window = &mut snapshot.windows[0];
    window.layout.blocks = vec![super::EDITOR];
    window.layout.tree = TiledLayout::Pane { pane: 0 };
    window.focus.focused_block_id = super::EDITOR;
    let confirmed = Arc::new(HostSnapshot::from(snapshot));
    host.update(&confirmed).unwrap();
    host.complete_undo(&request, Ok(receipt(&confirmed)), now)
        .unwrap()
        .unwrap();
    assert!(matches!(
        host.take_restored(),
        Some(Err(Error::RestoreSuperseded))
    ));
}
