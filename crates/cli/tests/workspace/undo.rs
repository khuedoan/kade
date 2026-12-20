use crate::fixture::{self, Host};
use kade_protocol::api::block::BlockEvent;
use kade_protocol::api::request::BlockRequest;

use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::request::{ApiRequest, ClientRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::{CloseTarget, SessionClose, SessionCloseGuard, UndoSelector};
use kade_protocol::api::window::WindowView;
use serde_json::{self, Value};
use std::path::Path;
use std::time::Duration;
use std::{fs, thread};

use super::tabs::{self, CLOSED};
use kade_client::api::{close_id, session_id};

#[test]
fn closing_a_tab_stops_input_until_the_original_process_is_restored() {
    use kade_client::terminal::Opening;
    use kade_protocol::terminal::{Address, AttachMode};

    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new"]);
    let pane = &host.name(tab.layout.blocks[0]);
    let mut viewer = fixture::connect(&host.socket);
    let process =
        Opening::bind(&mut viewer, Address::Lookup.open(AttachMode::Watch, pane)).unwrap();
    let send = |terminal| {
        ApiRequest::Block(BlockRequest::Event {
            process: terminal,
            event: BlockEvent::Text("echo unexpected > hidden-input\r".into()),
        })
    };

    host.run(&["window", "close", &tab.id.to_string()]);
    host.reject(&send(process));

    assert_eq!(host.undo(&["undo"]), tab);
    host.edit(&ApiRequest::Block(BlockRequest::Event {
        process,
        event: BlockEvent::Text("echo ready > visible-input\r".into()),
    }));
    fixture::wait_for("restored terminal input", || {
        host.path("visible-input").exists().then_some(())
    });
    assert!(!host.path("hidden-input").exists());
}

#[test]
fn explicit_targets_and_latest_undo_are_private_to_the_closing_client() {
    let host = Host::new();
    let entry: WindowView = host.json(&["window", "new"]);
    let first = Some("1".repeat(32).parse().unwrap());
    let second = Some("2".repeat(32).parse().unwrap());
    let mut close = fixture::close_tab(&host.socket, entry.id);
    let ApiRequest::Window(WindowRequest::Close { client, .. }) = &mut close else {
        unreachable!()
    };
    *client = first;
    host.edit(&close);
    for selector in [UndoSelector::Latest, UndoSelector::Window(entry.id)] {
        assert!(fixture::resolve_undo(&host, second, selector).is_err());
        assert!(fixture::resolve_undo(&host, None, selector).is_err());
    }
    let mut undo = fixture::resolve_undo(&host, first, UndoSelector::Latest).unwrap();
    let ApiRequest::Client(ClientRequest::UndoClose { client, .. }) = &mut undo else {
        unreachable!()
    };
    *client = second;
    host.reject(&undo);
    let undo = fixture::resolve_undo(&host, first, UndoSelector::Latest).unwrap();
    assert_eq!(host.tab(&undo), entry);
}

#[test]
fn undo_restores_retained_closes_in_reverse_order() {
    let host = Host::new();
    host.run(&["session", "new", "Work"]);
    let first: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let second: WindowView = host.json(&["window", "new"]);
    host.run(&["window", "close", &second.id.to_string()]);
    host.run(&["session", "close", "Work"]);
    assert_eq!(host.undo(&["undo"]), first);
    assert_eq!(host.undo(&["undo"]), second);
    assert!(fixture::resolve_undo(&host, None, UndoSelector::Latest).is_err());
}

#[test]
fn automatic_tab_names_respect_undo_in_their_own_session() {
    let host = Host::new();

    for name in ["Work", "Home"] {
        host.run(&["session", "new", name]);
    }

    let new_tab = |session| host.json::<WindowView>(&["window", "new", "--session", session]);
    let first = new_tab("Work");
    host.run(&["window", "rename", &first.id.to_string(), "TAB 2"]);
    host.run(&["window", "close", &first.id.to_string()]);

    assert_eq!(new_tab("Home").layout.name, "Tab 2");
    assert_eq!(new_tab("Work").layout.name, "Tab 3");

    let restored = host.undo(&["window", "undo", &first.id.to_string()]);
    assert_eq!(restored.layout.name, "TAB 2");

    host.run(&["window", "rename", &first.id.to_string(), "Build"]);
    assert_eq!(new_tab("Work").layout.name, "Tab 2");
}

#[test]
fn closing_a_session_restores_the_same_shells_in_one_catalog_update() {
    let host = Host::new();
    let group: Value = host.json(&["session", "new", "Work"]);
    let id = group["id"].as_str().unwrap();
    host.run(&["session", "new", "Other"]);
    let first: WindowView = host.json(&["window", "new", "--session", id]);
    let other: WindowView = host.json(&["window", "new", "--session", "Other"]);
    host.run(&["window", "new", "--session", id]);
    host.run(&[
        "window",
        "split",
        &first.id.to_string(),
        &first.layout.blocks[0].to_string(),
        "down",
    ]);

    let mut next = fixture::observe(&host.socket);
    let (before, tabs) = next();
    let pids = || {
        before
            .terminals
            .iter()
            .map(|pane| tabs::pid(&host.socket, &pane.name))
            .collect::<Vec<_>>()
    };
    let original = pids();

    host.run(&["session", "close", "work"]);
    let (closed, visible) = next();
    assert_eq!(closed.version.revision, before.version.revision + 1);
    let holds = fixture::closed_sessions(&host, None);
    assert_eq!(holds.len(), 1);
    let selection = holds[0].selection;
    assert_eq!(selection.id.to_string(), id);
    assert_eq!(selection.at, before.version);
    host.edit(&ApiRequest::Session(SessionRequest::close_with_guard(
        selection,
        None,
        SessionCloseGuard::Selection,
    )));
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        closed.version.revision
    );
    assert_eq!(visible, [other]);
    assert_eq!(closed.sessions[0].name, "Other");
    assert_eq!(closed.terminals.len(), before.terminals.len() - 3);
    assert_eq!(pids(), original);

    assert!(fixture::resolve_undo(&host, None, UndoSelector::Window(first.id)).is_err());

    host.reject(&ApiRequest::Session(SessionRequest::Create {
        id: id.parse().unwrap(),
        name: Some("Different".into()),
        initial_windows: Vec::new(),
    }));

    let restored: RestoreReceipt = host.json(&["session", "undo", id]);
    let expected: Vec<_> = tabs
        .iter()
        .filter(|window| window.session == first.session)
        .cloned()
        .collect();
    assert_eq!(restored.windows, expected);

    let (after, restored_tabs) = next();
    assert_eq!(restored.version, after.version);
    assert_eq!(after.version.revision, closed.version.revision + 1);
    assert_eq!(after.sessions, before.sessions);
    assert_eq!(
        serde_json::to_value(after.terminals).unwrap(),
        serde_json::to_value(&before.terminals).unwrap()
    );
    assert_eq!(restored_tabs, tabs);
    assert_eq!(pids(), original);
}

pub(super) fn set_undo_period(root: &Path, seconds: u16) {
    let directory = root.join("config/kade");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("config.lua"),
        format!("return {{ workspace = {{ undo_seconds = {seconds} }} }}"),
    )
    .unwrap();
}

#[test]
fn host_limits_reserve_slots_for_undo() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.lua"),
        "return { workspace = { max_sessions = 1, max_tabs = 1, max_terminals = 2 } }",
    )
    .unwrap();

    let host = Host::start(runtime);
    let rejects = |args: &[&str], limit: &str| {
        let result = host.command().args(args).output().unwrap();
        assert!(!result.status.success(), "{args:?}: {result:?}");
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains(limit), "{args:?}: {error}");
    };

    host.run(&["session", "new", "Work"]);
    let tab: WindowView = host.json(&["window", "new", "--session", "Work"]);
    rejects(&["session", "new", "Other"], "Session limit");
    rejects(&["window", "new"], "tab limit");
    rejects(
        &[
            "window",
            "split",
            &tab.id.to_string(),
            &tab.layout.blocks[0].to_string(),
            "right",
        ],
        "terminal limit",
    );

    host.run(&["session", "close", "Work"]);
    rejects(&["session", "new", "Other"], "Session limit");
    rejects(&["window", "new"], "tab limit");
    rejects(&["run", "--", "/bin/true"], "terminal limit");

    let restored = host.undo(&["session", "undo", "Work"]);
    assert_eq!(restored, tab);
}

#[test]
fn disabled_and_expired_undo_cannot_restore_a_pane_tab_or_session() {
    for seconds in [0, 1] {
        let runtime = fixture::private_runtime();
        set_undo_period(runtime.path(), seconds);
        let host = Host::start(runtime);
        let group: Value = host.json(&["session", "new", "Work"]);
        let session: WindowView = host.json(&["window", "new", "--session", "Work"]);
        let tab: WindowView = host.json(&["window", "new"]);
        let pane: WindowView = host.json(&["window", "new"]);

        let processes = [&session, &tab, &pane]
            .map(|tab| tabs::pid(&host.socket, &host.name(tab.layout.blocks[0])));
        let request = |command| fixture::workspace_request(&host.socket, &command);
        assert_eq!(fixture::observe(&host.socket)().0.undo_seconds, seconds);

        request(ApiRequest::Window(WindowRequest::CloseBlocks {
            at: host.version(),
            client: None,
            source: pane.id,
            terminals: vec![host.process(&host.name(pane.layout.blocks[0]))],
            close: CLOSED,
        }))
        .unwrap();
        host.run(&["window", "close", &tab.id.to_string()]);
        let undo_tab = fixture::resolve_undo(&host, None, UndoSelector::Window(tab.id));
        let selection = SessionClose {
            id: group["id"].as_str().unwrap().parse().unwrap(),
            close: close_id(),
            at: host.version(),
        };
        host.edit(&ApiRequest::Session(SessionRequest::close(selection, None)));

        if seconds != 0 {
            assert!(processes.iter().all(|pid| fixture::alive(pid)));
            thread::sleep(Duration::from_secs(seconds.into()));
            request(undo_tab.unwrap()).unwrap_err();
        } else {
            assert!(undo_tab.is_err());
        }

        assert!(fixture::resolve_undo(&host, None, UndoSelector::Window(tab.id)).is_err());
        for command in [
            ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Session(selection),
            }),
            ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Blocks(CLOSED),
            }),
        ] {
            request(command).unwrap_err();
        }

        fixture::wait_for("all expired shell processes to exit", || {
            (!processes.iter().any(|pid| fixture::alive(pid))).then_some(())
        });

        let (catalog, tabs) = fixture::observe(&host.socket)();
        assert_eq!(catalog.terminals.len(), 1);
        assert_eq!(catalog.terminals[0].name, "main");
        assert_eq!(tabs.len(), 0);
        host.run(&["session", "new", "Work"]);
    }
}

#[test]
fn sessions_restore_in_the_original_order_even_when_undone_out_of_order() {
    let runtime = fixture::private_runtime();
    set_undo_period(runtime.path(), 300);
    let host = Host::start(runtime);

    for session in ["A", "B", "C"] {
        host.run(&["session", "new", session]);
    }

    for session in ["A", "B", "A", "C", "B"] {
        host.run(&["window", "new", "--session", session]);
    }

    let (before, tabs) = fixture::observe(&host.socket)();
    assert_eq!(before.undo_seconds, 300);

    for order in [["A", "B"], ["B", "A"]] {
        host.run(&["session", "close", "A"]);
        host.run(&["session", "close", "B"]);

        for session in order {
            host.run(&["session", "undo", session]);
        }

        let (after, restored) = fixture::observe(&host.socket)();
        assert_eq!(after.sessions, before.sessions);
        assert_eq!(restored, tabs);
        assert_eq!(
            serde_json::to_value(after.terminals).unwrap(),
            serde_json::to_value(&before.terminals).unwrap()
        );
    }
}

#[test]
fn session_undo_keeps_earlier_tab_and_pane_closes_separate() {
    let host = Host::new();
    host.run(&["session", "new", "Work"]);
    let tab: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let pane: WindowView = host.json(&["window", "new", "--session", "Work"]);

    host.run(&["window", "close", &tab.id.to_string()]);
    fixture::workspace_request(
        &host.socket,
        &ApiRequest::Window(WindowRequest::CloseBlocks {
            at: host.version(),
            client: None,
            source: pane.id,
            terminals: vec![host.process(&host.name(pane.layout.blocks[0]))],
            close: CLOSED,
        }),
    )
    .unwrap();

    let undo_pane = || {
        fixture::workspace_request(
            &host.socket,
            &ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Blocks(CLOSED),
            }),
        )
    };

    host.run(&["session", "close", &tab.session.unwrap().to_string()]);
    let hint = "Restore session \"Work\" first";
    assert_eq!(undo_pane().unwrap_err(), hint);
    let undo_tab = fixture::resolve_undo(&host, None, UndoSelector::Window(tab.id)).unwrap();
    assert_eq!(
        fixture::workspace_request(&host.socket, &undo_tab).unwrap_err(),
        hint
    );

    let restored: RestoreReceipt = host.json(&["session", "undo", "work"]);
    assert_eq!(restored.windows, []);
    assert_eq!(host.run(&["window", "list"]), "");
    assert_eq!(undo_pane().unwrap().unwrap(), pane);
    let restored = host.undo(&["window", "undo", &tab.id.to_string()]);
    let mut expected = tab;
    expected.focus.is_active = false;
    assert_eq!(restored, expected);
}

#[test]
fn moving_tab_also_moves_its_pending_pane_undo() {
    let host = Host::new();
    let group: Value = host.json(&["session", "new", "Release"]);
    let group = group["id"].as_str().unwrap();
    let created: WindowView = host.json(&[
        "window",
        "new",
        "--session",
        "Release",
        "--cwd",
        host.root().to_str().unwrap(),
    ]);

    let tab = &created.id.to_string();
    let original = &host.name(created.layout.blocks[0]);
    let split: WindowView = host.json(&["window", "split", tab, original, "right"]);
    let pane = split.layout.blocks[1];
    let listed: WindowView = host.json(&["window", "list", "--session", "release"]);
    assert_eq!(listed.id, created.id);

    fixture::workspace_request(
        &host.socket,
        &ApiRequest::Window(WindowRequest::CloseBlocks {
            at: host.version(),
            client: None,
            source: created.id,
            terminals: vec![host.process(&host.name(pane))],
            close: CLOSED,
        }),
    )
    .unwrap();

    host.run(&["window", "session", "--none", tab]);
    host.run(&["session", "delete", group]);

    let restored = fixture::workspace_request(
        &host.socket,
        &ApiRequest::Client(ClientRequest::UndoClose {
            client: None,
            target: CloseTarget::Blocks(CLOSED),
        }),
    )
    .unwrap()
    .unwrap();

    assert_eq!(restored.id, created.id);
    assert_eq!(restored.session, None);
    assert!(restored.layout.blocks.contains(&pane));
}

#[test]
fn undo_preserves_neighbors_after_inserting_and_closing_other_sessions() {
    let host = Host::new();
    let create = |name: &str| -> WindowView {
        host.run(&["session", "new", name]);
        host.json(&["window", "new", "--session", name])
    };

    let [a, b, c] = ["A", "B", "C"].map(create);
    host.run(&["session", "close", "B"]);

    let d = create("D");
    host.run(&["session", "order", "D", "--before", "A"]);
    let inserted = d.id.to_string();
    host.run(&["window", "session", "A", &inserted]);
    host.run(&["window", "move", &inserted, "--before", &a.id.to_string()]);
    host.run(&["window", "session", "D", &inserted]);
    assert_eq!(
        fixture::observe(&host.socket)().1,
        [d.clone(), a.clone(), c.clone()]
    );
    host.run(&["session", "close", "C"]);

    host.run(&["session", "undo", "B"]);
    host.run(&["session", "undo", "C"]);

    let (catalog, tabs) = fixture::observe(&host.socket)();
    let names: Vec<_> = catalog.sessions.into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["D", "A", "B", "C"]);
    assert_eq!(tabs, [d, a, b, c]);
}

#[test]
fn session_names_cannot_hide_live_reserved_or_deleted_ids() {
    use kade_protocol::api::session::{SessionCreateReceipt, SessionView};
    use kade_protocol::{ErrorCode, Rejection, frame};

    let host = Host::new();
    let old: SessionCreateReceipt = host.json(&["session", "new", "Review"]);
    let current: SessionCreateReceipt = host.json(&["session", "new", "Build"]);
    let id = old.id.to_string();
    let assert_reserved = || {
        for name in [id.clone(), id.to_uppercase()] {
            for request in [
                ApiRequest::Session(SessionRequest::Create {
                    id: session_id(),
                    name: Some(name.clone()),
                    initial_windows: Vec::new(),
                }),
                ApiRequest::Session(SessionRequest::Rename {
                    id: current.id,
                    name,
                }),
            ] {
                let mut stream = fixture::send(&host.socket, &request);
                let (kind, body) = frame::read_frame(&mut stream).unwrap();
                assert_eq!(kind, b'e');
                assert_eq!(
                    Rejection::decode(&body).unwrap().code,
                    ErrorCode::InvalidRequest
                );
            }
        }
    };
    assert_reserved();
    let selection = SessionClose {
        id: old.id,
        close: close_id(),
        at: host.version(),
    };
    host.edit(&ApiRequest::Session(SessionRequest::close(selection, None)));
    assert_reserved();
    host.run(&["session", "undo", &id]);
    host.run(&["session", "delete", &id]);
    host.run(&["session", "rename", &current.id.to_string(), "Review"]);
    assert_reserved();
    host.reject(&ApiRequest::Session(SessionRequest::close(
        SessionClose {
            id: old.id,
            close: close_id(),
            at: host.version(),
        },
        None,
    )));
    host.reject(&ApiRequest::Session(SessionRequest::Move {
        id: current.id,
        before: Some(old.id),
    }));
    host.reject(&ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Session(selection),
    }));
    let remaining: SessionView = host.json(&["session", "list"]);
    assert_eq!(remaining.id, current.id);
    assert_eq!(remaining.name, old.name);
}
