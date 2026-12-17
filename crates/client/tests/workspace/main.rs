//! A client without a window uses the same admission and confirmation rules.

use kade_client::host::HostSnapshot;
use kade_client::session::structure::{
    LaunchDirectory, LaunchTarget, Rejection, Reply, Resolution, StructureRequest, Submission,
};
use kade_client::terminal::InputError;
use kade_client::workspace::{AdmittedEdit, Workspace};
use kade_protocol::api::session::SessionScope;

use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::window::{LayoutEdit, SplitRatio, SplitResize, TiledLayout, WindowView};
use kade_protocol::{BlockId, WindowId};
use serde_json::json;
use std::num::NonZeroU128;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

const SHELL: BlockId =
    BlockId(NonZeroU128::new(0x2222_2222_2222_2222_2222_2222_2222_2222).unwrap());
const EDITOR: BlockId =
    BlockId(NonZeroU128::new(0x3333_3333_3333_3333_3333_3333_3333_3333).unwrap());
const TAB: WindowId = WindowId(NonZeroU128::MIN);
const OTHER: WindowId = WindowId(NonZeroU128::MAX);

fn revision(epoch: &str, revision: u64, percent: u8) -> Arc<HostSnapshot> {
    let snapshot: WorkspaceSnapshot = serde_json::from_value(json!({
        "protocol":WORKSPACE_PROTOCOL,"epoch":epoch.repeat(32),"revision":revision,
        "host_build":{"version":"test"},"split_policy":"auto_balance","undo_seconds":60,
        "terminals":[
            {"name":"shell","block_id":SHELL,"process_id":"5".repeat(32)},
            {"name":"editor","block_id":EDITOR,"process_id":"6".repeat(32)}
        ],
        "sessions":[],
        "windows":[{"id":TAB, "is_active":true,"focused_block_id":SHELL,"layout":{"name":"build","blocks":[SHELL,EDITOR],
            "tree":{"k":"s","d":"x","r":f64::from(percent)/100.,"a":{"k":"p","i":0},"b":{"k":"p","i":1}}
        }}]
    }))
    .expect("valid workspace");
    Arc::new(snapshot.into())
}

fn resize(host: &mut Workspace, percent: u8) -> StructureRequest {
    let catalog = host.live().expect("connected");
    let edit = LayoutEdit::Split(SplitResize::Divider {
        first: catalog.process("shell").expect("live shell"),
        second: catalog.process("editor").expect("live editor"),
        ratio: SplitRatio::from_percent(percent).expect("valid split percentage"),
    });
    let Ok(AdmittedEdit {
        submission: Submission::Send(ready),
        projected: Some(view),
    }) = host.edit_layout(TAB, edit)
    else {
        panic!("expected admission")
    };
    assert_eq!(
        divider(&view),
        u32::from(percent),
        "the admitted divider matches the request"
    );
    ready.request().clone()
}

#[test]
fn two_hosts_with_equal_ids_confirm_only_their_own_write_in_either_order() {
    let original = revision("1", 1, 50);
    let next = revision("1", 2, 65);
    let mut left = Workspace::default();
    let mut right = Workspace::default();
    left.update(&original).expect("first host");
    right.update(&original).expect("second host");
    let a = resize(&mut left, 65);
    let b = resize(&mut right, 65);
    let reply = || Ok(next.catalog.version);

    assert!(
        right.complete(Reply::Edited(a.clone(), reply())).is_none(),
        "wrong host accepted reply"
    );
    left.update(&next).expect("catalog first");
    assert!(left.pending_write(TAB), "missing reply");
    assert!(
        matches!(
            left.complete(Reply::Edited(a, reply())),
            Some(Resolution {
                reconcile: true,
                result: Ok(_),
                ..
            })
        ),
        "missed confirmation"
    );
    assert!(
        matches!(
            right.complete(Reply::Edited(b, reply())),
            Some(Resolution {
                reconcile: false,
                result: Ok(_),
                ..
            })
        ),
        "exposed an old layout"
    );
    assert!(right.pending_write(TAB), "missing catalog");
    right.update(&next).expect("reply first");
    for host in [&mut left, &mut right] {
        assert!(!host.pending_write(TAB), "stuck change");
        assert!(host.update(&original).is_none(), "accepted stale catalog");
        assert_eq!(host.tab(TAB), next.tabs().first(), "lost confirmed split");
    }
}

#[test]
fn reconnect_and_restart_drop_pending_writes_but_keep_confirmed_data() {
    let mut host = Workspace::default();
    let original = revision("1", 5, 50);
    host.update(&original).expect("connected");
    let lost = resize(&mut host, 70);
    host.disconnect();
    assert!(
        host.update(&revision("1", 4, 40)).is_none(),
        "reopened an older revision"
    );
    assert!(host.live().is_none());
    assert_eq!(host.tab(TAB), original.tabs().first(), "lost cached state");
    assert!(
        matches!(
            host.edit_layout(TAB, LayoutEdit::Split(SplitResize::Balance)),
            Err(Rejection::Disconnected)
        ),
        "wrote while offline"
    );
    host.update(&original).expect("reconnected");
    let active = resize(&mut host, 60);
    assert!(
        host.complete(Reply::Edited(
            lost,
            Ok(revision("1", 2, 60).catalog.version)
        ))
        .is_none(),
        "old connection replied"
    );
    assert!(host.pending_write(TAB), "old reply removed current write");
    host.update(&revision("2", 1, 40)).expect("restarted");
    assert!(
        host.complete(Reply::Edited(
            active,
            Ok(revision("1", 2, 60).catalog.version)
        ))
        .is_none(),
        "accepted old generation"
    );
    assert!(
        !host.pending_write(TAB),
        "replayed uncertain write after restart"
    );
}

#[test]
fn a_failed_fence_never_reserves_a_new_tab() {
    let mut host = Workspace::default();
    host.update(&revision("1", 1, 50)).expect("connected");
    let _input = host
        .input_order()
        .unwrap()
        .input(&Arc::new(()), |_| Err(InputError::Full))
        .expect("preceding input");
    let target = LaunchTarget::Window {
        session: SessionScope::Ungrouped,
        directory: LaunchDirectory::Default,
    };
    assert!(
        matches!(
            host.launch_pane(OTHER, test_pane(1), target),
            Err(Rejection::Full)
        ),
        "accepted launch"
    );
    assert!(!host.opening(OTHER), "leaked reservation");
    assert!(!host.accepts_split(OTHER), "accepted a dependent split");
    assert!(
        !host.pending_write(OTHER),
        "left a worker waiting for a turn"
    );
}

#[test]
fn retaining_a_completed_request_cannot_block_the_next_write() {
    let mut host = Workspace::default();
    host.update(&revision("1", 1, 50)).unwrap();
    let first = resize(&mut host, 65);
    let reply = revision("1", 2, 65);
    host.complete(Reply::Edited(first.clone(), Ok(reply.catalog.version)))
        .unwrap()
        .result
        .unwrap();
    let second = resize(&mut host, 75);
    let (send, receive) = mpsc::channel();
    let worker = thread::spawn(move || send.send(second.wait()).unwrap());
    let delivered = receive.recv_timeout(Duration::from_secs(2));
    drop(first);
    worker.join().unwrap();
    delivered
        .expect("a completed request still owns its position")
        .unwrap();
}

#[test]
fn an_old_worker_cannot_send_after_its_tab_or_connection_disappears() {
    for invalidate in [Workspace::disconnect as fn(&mut Workspace), |host| {
        host.forget_tab(TAB);
    }] {
        let mut host = Workspace::default();
        host.update(&revision("1", 1, 50)).unwrap();
        let prior = host.input_order().unwrap().command().ok().unwrap();
        let request = resize(&mut host, 60);
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || tx.send(request.wait()).unwrap());
        invalidate(&mut host);
        let result = rx.recv_timeout(Duration::from_secs(2));
        drop(prior);
        worker.join().unwrap();
        assert_eq!(result.unwrap(), Err(Rejection::TabChanged));
    }
    let mut host = Workspace::default();
    host.update(&revision("1", 1, 50)).unwrap();
    let request = resize(&mut host, 75);
    let previous = host.update(&revision("2", 1, 50)).unwrap();
    assert_eq!(request.wait(), Err(Rejection::TabChanged));
    assert!(
        previous.restarted(),
        "new host run did not reset the engine"
    );
}

fn divider(tab: &WindowView) -> u32 {
    match &tab.layout.tree {
        TiledLayout::Split { ratio, .. } => ratio.percent(),
        TiledLayout::Pane { .. } => panic!("expected two panes"),
    }
}

fn test_pane(number: usize) -> kade_client::PaneId {
    kade_client::PaneIds::new()
        .nth(number - 1)
        .expect("pane fixture ID")
}
