//! Exercise the real desktop client over a local socket with a controlled peer.

mod activity;
mod attachment;
mod layout;
mod recovery;
mod rename;

use super::{CloseEvent, Event, Host, UndoRequest};
use crate::session::{NEXT_BOOT, TEST_BOOT};
use anyhow::Result;
use async_channel::{Receiver, Sender};
use kade_client::PaneId;
use kade_client::block::label::Rename;
use kade_client::session::SessionEdit;
use kade_client::session::structure::{Change, PaneClose, Resolution, Submission};
use kade_client::workspace::close::{GroupClose, UndoTarget};
use kade_client::workspace::work::{Dispatch, Finished};
use kade_client::workspace::{CatalogEdit, MoveRequest, Workspace};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{COMMAND, PROBE};
use kade_protocol::api::session::SessionClose;
use kade_protocol::api::window::{SplitAxis, TiledLayout, WindowLayout};
use kade_protocol::{BootId, ErrorCode, WindowId, frame};
use serde_json::{Value, json};
use std::io::{ErrorKind, Read as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(5);

fn accept(listener: &UnixListener) -> Result<UnixStream> {
    let deadline = Instant::now() + TIMEOUT;

    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(TIMEOUT))?;
                return Ok(stream);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn receive<T>(events: &Receiver<T>) -> Result<T> {
    let deadline = Instant::now() + TIMEOUT;

    loop {
        match events.try_recv() {
            Ok(event) => return Ok(event),
            Err(async_channel::TryRecvError::Empty) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

struct Peer<T = Event> {
    listener: UnixListener,
    events: Receiver<T>,
    _directory: TempDir,
}

impl<T> Peer<T> {
    fn start(request: impl FnOnce(Host, Sender<T>)) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let listener = UnixListener::bind(dir.path().join("tty.sock"))?;
        listener.set_nonblocking(true)?;

        let (tx, events) = async_channel::unbounded();
        request(
            Host::directory(dir.path()).expect("workspace directory"),
            tx,
        );

        Ok(Self {
            listener,
            events,
            _directory: dir,
        })
    }

    fn event(&self) -> Result<T> {
        receive(&self.events)
    }

    fn assert_idle(&self) {
        assert_eq!(
            self.listener.accept().unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }
}

impl Peer {
    fn close_event(&self) -> Result<CloseEvent> {
        let Event::Close(run, outcome) = self.event()? else {
            panic!("expected a close reply");
        };
        assert_eq!(run, TEST_BOOT, "lost the originating epoch");
        Ok(outcome?)
    }

    fn discover(&self) -> Result<UnixStream> {
        self.discover_in(TEST_BOOT)
    }

    fn discover_in(&self, epoch: BootId) -> Result<UnixStream> {
        self.answer_probe(&json!({
            "protocol": WORKSPACE_PROTOCOL, "epoch": epoch, "host_build": {"version": "1.0"},
        }))
    }

    /// Reply with an error if discovery has no metadata.
    fn answer_probe(&self, info: &Value) -> Result<UnixStream> {
        let mut stream = accept(&self.listener)?;
        assert_eq!(
            frame::read_frame(&mut stream)?,
            (PROBE, WORKSPACE_PROTOCOL.to_be_bytes().to_vec())
        );
        if info.is_null() {
            ErrorCode::Rejected.write(&mut stream, "Access denied")?;
        } else {
            frame::write_frame(&mut stream, PROBE, &serde_json::to_vec(info)?)?;
        }
        Ok(stream)
    }
}

fn command(stream: &mut UnixStream) -> Result<Value> {
    let (kind, body) = frame::read_frame(stream)?;
    assert_eq!(kind, COMMAND);
    Ok(serde_json::from_slice(&body)?)
}

fn closing(name: &str, title: &str) -> PaneClose {
    PaneClose {
        process: super::scene_process(name),
        title: title.into(),
    }
}

fn tab() -> WindowLayout {
    WindowLayout {
        name: "Tasks".into(),
        automatic_name: false,
        blocks: vec![super::scene_process("shell").block],
        tree: TiledLayout::Pane { pane: 0 },
        floating: Vec::new(),
    }
}

#[test]
fn closing_a_window_stops_an_idle_subscription_on_the_next_heartbeat() -> Result<()> {
    use kade_client::host::{Change, ServerEngine};
    use kade_protocol::api::framing::CATALOG_SUBSCRIBE;

    for initial in [false, true] {
        let mut sync = ServerEngine::default();
        let peer = Peer::start(|host, events| {
            let endpoint = sync.endpoint();
            thread::spawn(move || {
                host.watch_catalog(
                    &endpoint,
                    || events.is_closed(),
                    |event| events.send_blocking(event).is_ok(),
                );
            });
        })?;
        assert!(sync.receive(peer.event()?, Instant::now()).is_none());
        let mut stream = accept(&peer.listener)?;
        assert_eq!(frame::read_frame(&mut stream)?.0, CATALOG_SUBSCRIBE);

        if initial {
            let catalog = super::catalog(TEST_BOOT, 1, &json!([]));
            frame::write_frame(&mut stream, b'm', &serde_json::to_vec(&catalog)?)?;
            assert!(matches!(
                sync.receive(peer.event()?, Instant::now()),
                Some(Change::Connected(_))
            ));
        }

        peer.events.close();
        frame::write_frame(&mut stream, b'h', &[])?;
        assert_eq!(stream.read(&mut [0])?, 0, "stream survived closure");
        peer.assert_idle();
    }
    Ok(())
}

fn single_tab() -> Result<Workspace> {
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    let mut data = super::catalog(
        "1".repeat(32).parse().unwrap(),
        1,
        &json!([{"name":"shell"}]),
    );
    data["windows"] = json!([{"id":"a".repeat(32), "is_active":true,"focused_block_id":super::scene_process("shell").block,"layout":{"name":"Build", "blocks":[super::scene_process("shell").block], "tree":{"k":"p","i":0}}}]);
    let snapshot: WorkspaceSnapshot = serde_json::from_value(data)?;
    let mut structure = Workspace::default();
    structure.update(&Arc::new(snapshot.into())).unwrap();
    Ok(structure)
}

#[test]
fn a_queued_tab_change_cannot_cross_a_restart() -> Result<()> {
    let change = single_tab()?.tab_title("a".repeat(32).parse().unwrap(), Some("Build".into()))?;
    let peer = Peer::start(|host, tx| update_tab(host, change, tx))?;
    let mut stream = peer.discover_in(NEXT_BOOT)?;
    assert_eq!(stream.read(&mut [0])?, 0, "tab write crossed the restart");
    assert!(
        matches!(peer.event()?, Event::CatalogRejected(_, _)),
        "missing refusal"
    );
    peer.assert_idle();
    Ok(())
}

#[test]
fn a_tab_transfer_rejects_an_unrelated_confirmation() -> Result<()> {
    let mut view = single_tab()?;
    let id: WindowId = "a".repeat(32).parse().unwrap();
    let selection = vec![id];
    let edit = view.assign_tabs(selection, None, Some(id))?;
    let peer = Peer::start(|host, tx| update_tab(host, edit, tx))?;
    let mut stream = peer.discover_in("1".repeat(32).parse().unwrap())?;
    let request = command(&mut stream)?;
    assert_eq!(request["op"], "window.transfer");
    let mut wrong = view.tab(id).unwrap().clone();
    wrong.id = "b".repeat(32).parse().unwrap();
    frame::write_frame(&mut stream, b't', &serde_json::to_vec(&wrong)?)?;
    frame::write_frame(&mut stream, b'x', &[])?;
    let Event::CatalogRejected(change, _) = peer.event()? else {
        panic!("missing receipt rejection");
    };
    assert!(view.reject_catalog_edit(&change));
    assert!(!view.take_session_change(Some(id)));
    peer.assert_idle();
    Ok(())
}

#[test]
fn a_pane_move_cannot_cross_a_restart() -> Result<()> {
    use kade_client::workspace::MoveTarget;
    let mut structure = single_tab()?;
    let pane = TerminalBinding {
        name: "shell".into(),
        process: structure.live().unwrap().process("shell").unwrap(),
    };
    let change =
        structure.begin_move("a".repeat(32).parse().unwrap(), &pane, MoveTarget::NewTab)?;
    let peer = Peer::start(|host, tx| move_pane(host, change, tx))?;
    let mut stream = peer.discover_in(NEXT_BOOT)?;
    assert_eq!(stream.read(&mut [0])?, 0, "move crossed the restart");
    assert!(
        matches!(peer.event()?, Event::PaneMoved(_, Err(_))),
        "missing refusal"
    );
    peer.assert_idle();
    Ok(())
}

#[test]
fn a_queued_session_save_cannot_write_to_a_restarted_host() -> Result<()> {
    for edit in [
        SessionEdit::create(TEST_BOOT, None),
        SessionEdit::rename(TEST_BOOT, "a".repeat(32).parse().unwrap(), "Build".into()),
    ] {
        let peer = Peer::start(|host, tx| save_session(host, edit, tx))?;
        let mut stream = peer.discover_in(NEXT_BOOT)?;
        assert_eq!(
            stream.read(&mut [0])?,
            0,
            "session edit crossed the restart"
        );
        assert!(
            matches!(peer.event()?, Event::SessionSaved { result: Err(_), .. }),
            "missing refusal"
        );
        peer.assert_idle();
    }
    Ok(())
}

#[test]
fn saved_sessions_confirm_the_requested_id_and_name() -> Result<()> {
    let create = |name: Option<&str>| {
        let request = SessionEdit::create(TEST_BOOT, name.map(str::to_owned));
        let wire = json!({"op": "session.create", "id": request.id(), "name": name});
        (request, wire)
    };
    let rename = || {
        let request =
            SessionEdit::rename(TEST_BOOT, "a".repeat(32).parse().unwrap(), "Work".into());
        let wire = json!({"op": "session.rename", "id": request.id(), "name": "Work"});
        (request, wire)
    };

    let other = "b".repeat(32);
    for ((token, expected), other_id, reply_name, valid) in [
        (create(None), None, "Assigned name", true),
        (create(None), Some(&other), "Assigned name", false),
        (create(None), None, " trailing ", false),
        (create(Some("Build")), None, "Build", true),
        (create(Some("Build")), None, "Old name", false),
        (rename(), None, "Work", true),
        (rename(), Some(&other), "Work", false),
        (rename(), None, "Old name", false),
        (rename(), None, "bad\nname", false),
    ] {
        let peer = Peer::start(|host, tx| save_session(host, token.clone(), tx))?;
        let mut stream = peer.discover()?;
        assert_eq!(command(&mut stream)?, expected);

        let reply_id = other_id.cloned().unwrap_or_else(|| token.id().to_string());
        let row = if token.creates_session() {
            json!({
                "id": reply_id, "name": reply_name,
                "version": {"epoch": TEST_BOOT, "revision": 1}, "initial_windows": [],
            })
        } else {
            json!({"id": reply_id, "name": reply_name})
        };
        frame::write_frame(&mut stream, b't', &serde_json::to_vec(&row)?)?;
        frame::write_frame(&mut stream, b'x', &[])?;

        let Event::SessionSaved { request, result } = peer.event()? else {
            panic!("missing save result");
        };

        assert!(request.matches(&token));
        if valid {
            let saved = result?;
            assert_eq!(saved.id, token.id());
            assert_eq!(saved.name, reply_name);
        } else {
            result.expect_err("inconsistent session confirmation");
        }
        peer.assert_idle();
    }

    Ok(())
}

fn close_engine(run: BootId) -> Workspace {
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    let mut data = super::catalog(run, 1, &json!([{"name":"first"},{"name":"second"}]));
    data["sessions"] = json!([{"id":"a".repeat(32),"name":"Tasks"}]);
    data["windows"] = json!(["first", "second"].map(|name| {
        let block = super::scene_process(name).block;
        let first = name == "first";
        json!({"id": if first {"a".repeat(32)} else {"b".repeat(32)}, "is_active":first,
               "focused_block_id":block,"layout":{"name":name,"blocks":[block],"tree":{"k":"p","i":0}}})
    }));
    let snapshot: WorkspaceSnapshot = serde_json::from_value(data).unwrap();
    let mut engine = Workspace::default();
    engine.update(&Arc::new(snapshot.into())).unwrap();
    engine
}

fn close(host: Host, run: BootId, op: &str, tx: Sender<Event>, view: &mut Workspace) {
    let [first, second] = ["a", "b"].map(|id| id.repeat(32).parse().unwrap());
    match op {
        "window.close" => {
            let engine = close_engine(run);
            let tabs = [first, second]
                .into_iter()
                .map(|id| engine.review_tab(id, None).unwrap())
                .collect();
            let request = engine.close_tabs(second, tabs, "2 tabs".into()).unwrap();
            close_group(host, request, tx);
        }
        "window.close_blocks" => {
            let selection = vec![closing("shell", "Tasks")];
            let submission = view.close_panes(first, selection).unwrap();
            dispatch(view, &host, submission, tx);
        }
        "session.close" => {
            let id = "a".repeat(32).parse().unwrap();
            let request = close_engine(run).close_session(id, None).unwrap();
            close_group(host, request, tx);
        }
        _ => panic!("unexpected close operation {op}"),
    }
}

fn confirm_close(stream: &mut UnixStream, request: &Value) -> Result<()> {
    let receipt = json!({
        "close": request["close"],
        "version": {"epoch": request["at"]["epoch"], "revision": 2},
        "undo_before_ms": 60_000,
    });
    frame::write_message(stream, b't', &serde_json::to_vec(&receipt)?)?;
    frame::write_frame(stream, b'x', &[])?;
    Ok(())
}

#[test]
fn close_matches_lean() -> Result<()> {
    let traces = include_str!("../../tests/fixtures/close.tsv");
    assert_eq!(traces.lines().count(), 15);

    for trace in traces.lines() {
        let [protocol, op, writes]: [&str; 3] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let run = TEST_BOOT;
        let id = "a".repeat(32).parse().expect("valid window ID");
        let mut view = pane_workspace(id, run, &["shell"])?;
        let peer = Peer::start(|host, tx| close(host, run, op, tx, &mut view))?;
        let mut first = peer.answer_probe(&match protocol {
            "failed" => Value::Null,
            version => json!({
                "protocol": version.parse::<u16>()?, "epoch": TEST_BOOT, "host_build": {"version": "1.0"},
            }),
        })?;

        if writes == "0" {
            assert_eq!(first.read(&mut [0])?, 0, "unexpected mutation for {trace}");
            if op == "window.close_blocks" {
                assert!(finish_edit(&mut view, &peer)?.result.is_err());
            } else {
                assert!(peer.close_event().is_err());
            }
            peer.assert_idle();
            continue;
        }

        assert_eq!(writes, "1");
        let request = command(&mut first)?;
        assert_eq!(request["op"], op);
        assert_eq!(request["at"], json!({"epoch":run,"revision":1}));
        confirm_close(&mut first, &request)?;
        let target = if op == "window.close_blocks" {
            let result = finish_edit(&mut view, &peer)?;
            assert_eq!(result.window, id);
            assert!(matches!(result.result?, Change::Closed(_)));
            closed_panes(&mut view, "Tasks")?
        } else {
            peer.close_event()?.target
        };
        assert_close_target(op, &request, target);
        peer.assert_idle();
    }

    Ok(())
}

fn assert_close_target(op: &str, request: &Value, target: UndoTarget) {
    let id = match (op, target) {
        ("window.close", UndoTarget::Tabs { close, focus }) => {
            assert_eq!(
                request["selection"],
                json!(["a".repeat(32), "b".repeat(32)])
            );
            assert_eq!(focus[0].1, super::scene_process("second").block);
            assert_eq!(focus[1].1, super::scene_process("first").block);
            close
        }
        ("session.close", UndoTarget::Session { selection, .. }) => {
            assert_eq!(request["id"], "a".repeat(32));
            assert_eq!(json!(selection.id), request["id"]);
            selection.close
        }
        ("window.close_blocks", UndoTarget::Panes { id, close, .. }) => {
            assert_eq!(request["source"], "a".repeat(32));
            assert_eq!(json!(id), request["source"]);
            close
        }
        _ => panic!("wrong reservation for {op}"),
    };
    assert_eq!(json!(id), request["close"]);
}

#[test]
fn lean_undo_replies() -> Result<()> {
    let id = |digit: &str| digit.repeat(32);
    for trace in include_str!("../../tests/fixtures/undo-replies.tsv").lines() {
        let [op, rows, expected]: [&str; 3] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let target = match op {
            "single" => UndoTarget::Tabs {
                close: id("1").parse().unwrap(),
                focus: vec![(id("a").parse().unwrap(), super::scene_process("x").block)],
            },
            "pane" | "panes" => UndoTarget::Panes {
                id: id("a").parse().unwrap(),
                panes: if op == "pane" {
                    vec![super::scene_process("x").block]
                } else {
                    vec![
                        super::scene_process("x").block,
                        super::scene_process("y").block,
                    ]
                },
                close: id("1").parse().expect("valid close ID"),
            },
            "session" => UndoTarget::Session {
                selection: SessionClose {
                    id: id("d").parse().expect("valid session ID"),
                    close: id("1").parse().expect("valid close ID"),
                    at: CatalogVersion {
                        epoch: TEST_BOOT,
                        revision: 1,
                    },
                },
                pane: None,
            },
            "selection" => UndoTarget::Tabs {
                close: id("1").parse().expect("valid close ID"),
                focus: vec![
                    (id("a").parse().unwrap(), super::scene_process("x").block),
                    (id("b").parse().unwrap(), super::scene_process("y").block),
                ],
            },
            _ => panic!("unexpected request {trace}"),
        };

        let undo = Arc::new(UndoRequest {
            epoch: TEST_BOOT,
            target,
        });
        let peer = Peer::start(|host, tx| execute_undo(host, Arc::clone(&undo), tx))?;
        let mut link = peer.discover()?;
        let request = command(&mut link)?;
        assert_eq!(request["op"], "client.undo_close");
        let key = match op {
            "single" => "selection",
            "pane" | "panes" => "blocks",
            _ => op,
        };
        assert!(request["target"].get(key).is_some(), "{trace}");

        let mut windows = Vec::new();
        for row in rows.split(',').filter(|row| *row != "-") {
            let mut restored = tab();
            let tail = row.len() - 1;
            restored.blocks = row[1..tail]
                .chars()
                .map(|c| super::scene_process(&c.to_string()).block)
                .collect();
            if restored.blocks.len() == 2 {
                assert!(restored.tree.split(0, 1, SplitAxis::Horizontal));
            }
            let record = json!({
                "id":id(&row[..1]), "layout":restored, "focused_block_id":restored.blocks.first(),"is_active":true,
                "session":if &row[tail..=tail] == "s" {id("d")} else {id("e")},
            });
            windows.push(record);
        }
        let receipt = json!({"version":{"epoch":TEST_BOOT,"revision":2},"windows":windows});
        frame::write_message(&mut link, b't', &serde_json::to_vec(&receipt)?)?;
        frame::write_frame(&mut link, b'x', &[])?;

        let Event::UndoFinished(reply, result) = peer.event()? else {
            panic!("unexpected reply {trace}");
        };
        assert!(Arc::ptr_eq(&undo, &reply), "wrong Undo request for {trace}");
        let accepted = result.is_ok();
        assert_eq!(accepted, expected.parse::<bool>()?, "{trace}");
        peer.assert_idle();
    }

    Ok(())
}

#[test]
fn group_close_and_undo_refuse_a_restarted_host() -> Result<()> {
    for op in [
        "window.close",
        "window.close_blocks",
        "session.close",
        "client.undo_close",
    ] {
        let undo = Arc::new(UndoRequest {
            epoch: TEST_BOOT,
            target: UndoTarget::Session {
                selection: SessionClose {
                    id: "a".repeat(32).parse().expect("valid session ID"),
                    close: "b".repeat(32).parse().expect("valid close ID"),
                    at: CatalogVersion {
                        epoch: TEST_BOOT,
                        revision: 1,
                    },
                },
                pane: None,
            },
        });
        let mut view = pane_workspace(
            "a".repeat(32).parse().expect("valid window ID"),
            TEST_BOOT,
            &["shell"],
        )?;
        let peer = Peer::start(|host, tx| match op {
            "window.close" | "window.close_blocks" | "session.close" => {
                close(host, TEST_BOOT, op, tx, &mut view);
            }
            _ => execute_undo(host, Arc::clone(&undo), tx),
        })?;
        let mut stream = peer.discover_in(NEXT_BOOT)?;
        assert_eq!(stream.read(&mut [0])?, 0, "{op} crossed the restart");

        match op {
            "client.undo_close" => assert!(
                matches!(peer.event()?, Event::UndoFinished(reply, Err(_)) if Arc::ptr_eq(&undo, &reply)),
                "missing Undo refusal"
            ),
            "window.close_blocks" => {
                assert!(finish_edit(&mut view, &peer)?.result.is_err());
            }
            _ => assert!(peer.close_event().is_err(), "missing {op} refusal"),
        }
        peer.assert_idle();
    }
    Ok(())
}

#[test]
fn hosted_panes_close_together_or_stay_open() -> Result<()> {
    let id: WindowId = "a".repeat(32).parse().unwrap();
    for accept in [false, true] {
        let mut view = pane_workspace(id, TEST_BOOT, &["left", "right"])?;
        let peer = Peer::start(|host, tx| {
            let selection = vec![closing("left", "Left"), closing("right", "Right")];
            let submission = view.close_panes(id, selection).unwrap();
            dispatch(&view, &host, submission, tx);
        })?;
        let mut stream = peer.discover()?;
        let edit = command(&mut stream)?;
        assert_eq!(edit["op"], "window.close_blocks");
        assert_eq!(edit["source"], json!(id));
        assert_eq!(
            edit["terminals"],
            json!([super::scene_process("left"), super::scene_process("right")])
        );
        if accept {
            confirm_close(&mut stream, &edit)?;
            let reply = finish_edit(&mut view, &peer)?;
            assert_eq!(reply.window, id);
            assert!(matches!(reply.result?, Change::Closed(_)));
            let UndoTarget::Panes { id: tab, panes, .. } = closed_panes(&mut view, "2 panes")?
            else {
                panic!("expected a pane reservation");
            };
            assert_eq!(tab, id);
            assert_eq!(
                panes,
                ["left", "right"].map(|name| super::scene_process(name).block)
            );
        } else {
            ErrorCode::Rejected.write(&mut stream, "Commit failed")?;
            let reply = finish_edit(&mut view, &peer)?;
            assert_eq!(reply.window, id);
            assert!(reply.result.is_err());
            assert!(view.begin_undo(Instant::now()).is_none());
        }
        peer.assert_idle();
    }
    Ok(())
}

fn pane_workspace(id: WindowId, run: BootId, names: &[&str]) -> Result<Workspace> {
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    let panes = names
        .iter()
        .map(|name| json!({"name":name}))
        .collect::<Vec<_>>();
    let mut data = super::catalog(run, 1, &json!(panes));
    let blocks = names
        .iter()
        .map(|name| super::scene_process(name).block)
        .collect::<Vec<_>>();
    if let Some(first) = blocks.first() {
        let tree = match blocks.len() {
            1 => json!({"k":"p","i":0}),
            2 => json!({"k":"s","d":"x","r":0.5,"a":{"k":"p","i":0},"b":{"k":"p","i":1}}),
            _ => unreachable!(),
        };
        data["windows"] = json!([{"id":id, "is_active":true, "focused_block_id":first,
            "layout":{"name":"Build", "blocks":blocks, "tree":tree}}]);
    }
    let snapshot: WorkspaceSnapshot = serde_json::from_value(data)?;
    let mut view = Workspace::default();
    view.update(&Arc::new(snapshot.into())).unwrap();
    Ok(view)
}

fn closed_panes(view: &mut Workspace, label: &str) -> Result<UndoTarget> {
    use kade_protocol::api::catalog::WorkspaceSnapshot;
    let latest: WorkspaceSnapshot =
        serde_json::from_value(super::catalog(TEST_BOOT, 2, &json!([])))?;
    view.update(&Arc::new(latest.into())).unwrap();
    let now = Instant::now();
    assert_eq!(view.undo_label(now).as_deref(), Some(label));
    let saved = view.begin_undo(now).expect("expected a pane reservation");
    Ok(saved.target.clone())
}

fn dispatch(view: &Workspace, host: &Host, submission: Submission, events: Sender<Event>) {
    let Submission::Send(ready) = submission else {
        panic!("idle host queued an edit");
    };
    let Dispatch::Worker(work) =
        view.dispatch_structure(host, ready, |_| unreachable!(), |_| unreachable!())
    else {
        panic!("missing edit")
    };
    super::start(work, events);
}

fn finish_edit(view: &mut Workspace, peer: &Peer) -> Result<Resolution> {
    let Event::Mutation(reply) = peer.event()? else {
        panic!("expected a worker reply")
    };
    let Some(Finished::Structure(change)) = view.finish(reply, Instant::now()) else {
        panic!("lost request identity")
    };
    Ok(change)
}

fn update_tab(host: Host, edit: CatalogEdit, events: Sender<Event>) {
    thread::spawn(move || {
        if let Err(error) = host.edit_catalog(&edit) {
            Event::CatalogRejected(edit, error).notify(&events);
        }
    });
}

fn save_session(host: Host, request: SessionEdit, events: Sender<Event>) {
    Event::spawn(events, move || {
        let result = host.save_session(&request);
        Event::SessionSaved { request, result }
    });
}

fn rename_pane(host: Host, id: PaneId, request: Rename, events: Sender<Event>) {
    Event::spawn(events, move || {
        let result = host.rename_pane(&request);
        Event::PaneRenamed(id, request, result)
    });
}

fn move_pane(host: Host, request: MoveRequest, events: Sender<Event>) {
    Event::spawn(events, move || {
        let result = host.move_pane(&request);
        Event::PaneMoved(request, result)
    });
}

fn close_group(host: Host, request: GroupClose, events: Sender<Event>) {
    Event::spawn(events, move || {
        let (run, result) = request.execute(&host);
        Event::Close(run, result)
    });
}

fn execute_undo(host: Host, request: Arc<UndoRequest>, events: Sender<Event>) {
    Event::spawn(events, move || {
        let result = host.undo(&request);
        Event::UndoFinished(request, result)
    });
}
