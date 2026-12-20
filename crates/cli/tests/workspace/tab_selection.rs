use super::tabs;
use crate::fixture::{self, Host};
use kade_client::api::{close_id, window_id};
use kade_client::host::Host as ClientHost;
use kade_client::workspace::{TabPosition, Workspace};
use kade_protocol::{ProcessRef, WindowId};

use kade_protocol::api::catalog::{Catalog, WorkspaceSnapshot};
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, ClientRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::{CloseTarget, SessionCreateReceipt, SessionView};
use kade_protocol::api::window::{
    FloatingBounds, FloatingEdit, TiledLayout, WindowCloseGuard, WindowView, window_move_range,
};
use kade_protocol::frame;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::{array, fs, slice};

fn activated(mut window: WindowView) -> WindowView {
    window.focus.is_active = true;
    window
}

fn create(socket: &Path) -> WindowView {
    fixture::json(socket, &["window", "new", "--focus=false"])
}

fn live_workspace(host: &Host, workspace: &mut Workspace) {
    let (catalog, windows) = fixture::observe(&host.socket)();
    workspace
        .update(&Arc::new(WorkspaceSnapshot { catalog, windows }.into()))
        .unwrap();
}

#[test]
fn client_moves_later_with_interleaved_sessions() {
    for creation in [
        &["One", "One", "One"][..],
        &["One", "Two", "One"],
        &["One", "Two", "One", "One"],
        &["Two", "One", "One"],
        &["One", "One", "Two"],
    ] {
        let host = Host::new();
        host.run(&["session", "new", "One"]);
        if creation.contains(&"Two") {
            host.run(&["session", "new", "Two"]);
        }
        let mut one = Vec::new();
        let mut two = Vec::new();
        for name in creation {
            let tab: WindowView = host.json(&["window", "new", "--session", name]);
            if *name == "One" {
                one.push(tab.id);
            } else {
                two.push(tab.id);
            }
        }

        let mut workspace = Workspace::default();
        live_workspace(&host, &mut workspace);
        let last = one.len() - 1;
        let edit = workspace
            .move_tabs(vec![one[last - 1]], TabPosition::After(one[last]))
            .unwrap()
            .expect("two tabs need to swap");
        ClientHost::socket(&host.socket)
            .unwrap()
            .edit_catalog(&edit)
            .unwrap();

        one.swap(last - 1, last);
        let actual: Vec<_> = fixture::observe(&host.socket)()
            .1
            .into_iter()
            .map(|tab| tab.id)
            .collect();
        one.extend(two);
        assert_eq!(actual, one, "{creation:?}");
    }
}

#[test]
fn client_moves_ungrouped_tabs_beside_the_exact_target_after_a_host_reorder() {
    let host = Host::new();
    host.run(&["session", "new", "Work"]);
    let anchor = create(&host.socket).id;
    let named: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let [near, external, retained, far]: [WindowId; 4] =
        array::from_fn(|_| create(&host.socket).id);
    let client = ClientHost::socket(&host.socket).unwrap();
    let mut workspace = Workspace::default();
    live_workspace(&host, &mut workspace);

    let target = TabPosition::After(anchor);
    host.edit(&ApiRequest::Window(WindowRequest::Move {
        selection: vec![external],
        before: Some(anchor),
    }));
    live_workspace(&host, &mut workspace);

    let move_tabs = |workspace: &mut Workspace, selection, position| {
        let edit = workspace.move_tabs(selection, position).unwrap().unwrap();
        client.edit_catalog(&edit).unwrap();
        live_workspace(&host, workspace);
    };
    let order = |workspace: &Workspace| {
        workspace
            .tabs()
            .iter()
            .map(|tab| tab.id)
            .collect::<Vec<_>>()
    };
    move_tabs(&mut workspace, vec![far, near], target);
    assert_eq!(
        order(&workspace),
        [named.id, external, anchor, near, far, retained]
    );
    move_tabs(
        &mut workspace,
        vec![far, near],
        TabPosition::Before(external),
    );
    assert_eq!(
        order(&workspace),
        [named.id, near, far, external, anchor, retained]
    );

    assert!(
        workspace
            .move_tabs(vec![far, near], TabPosition::Before(external))
            .unwrap()
            .is_none()
    );
    for (selection, position) in [
        (vec![near], TabPosition::After(named.id)),
        (vec![near, named.id], TabPosition::Before(anchor)),
        (vec![near], TabPosition::Before(near)),
        (vec![near], TabPosition::After(window_id())),
        (vec![near, near], TabPosition::After(anchor)),
        (vec![], TabPosition::Before(anchor)),
    ] {
        assert!(workspace.move_tabs(selection, position).is_err());
    }
}

#[test]
fn a_stale_close_id_cannot_undo_a_later_close_of_the_same_tab() {
    let host = Host::new();
    let tab = create(&host.socket);
    let first = close_id();
    host.edit(&ApiRequest::Window(WindowRequest::Close {
        guard: WindowCloseGuard::Selection,
        at: host.version(),
        selection: vec![tab.id],
        client: None,
        close: first,
    }));
    let undo = ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Selection(first),
    });
    assert_eq!(host.tab(&undo), tab);
    host.run(&["window", "close", &tab.id.to_string()]);
    host.reject(&undo);
    assert_eq!(host.run(&["window", "list"]), "");
    assert_eq!(host.undo(&["window", "undo", &tab.id.to_string()]), tab);
}

#[test]
fn cli_moves_and_restores_a_noncontiguous_selection_in_one_revision() {
    let host = Host::new();
    let [a, b, c, d] = array::from_fn(|_| create(&host.socket));
    host.run(&[
        "window",
        "split",
        &b.id.to_string(),
        &b.layout.blocks[0].to_string(),
        "down",
        "--focus=false",
    ]);

    let mut next = fixture::observe(&host.socket);
    let (initial, tabs) = next();
    let b = &tabs[1];
    let pids = || {
        initial
            .terminals
            .iter()
            .map(|pane| tabs::pid(&host.socket, &pane.name))
            .collect::<Vec<_>>()
    };
    let original = pids();

    host.run(&[
        "window",
        "move",
        &d.id.to_string(),
        &b.id.to_string(),
        "--before",
        &a.id.to_string(),
    ]);
    let (moved, order) = next();
    assert_eq!(moved.version.revision, initial.version.revision + 1);
    assert_eq!(order, [b.clone(), d.clone(), a.clone(), c.clone()]);

    host.run(&["window", "close", &a.id.to_string(), &b.id.to_string()]);
    let (closed, visible) = next();
    assert_eq!(closed.version.revision, moved.version.revision + 1);
    assert_eq!(visible, [d, activated(c)]);
    assert_eq!(closed.terminals.len(), initial.terminals.len() - 3);

    host.run(&["window", "undo", &b.id.to_string()]);
    let (restored, reopened) = next();
    assert_eq!(restored.version.revision, closed.version.revision + 1);
    assert_eq!(reopened, order);
    assert_eq!(pids(), original);
    assert_eq!(
        serde_json::to_value(restored.terminals).unwrap(),
        serde_json::to_value(initial.terminals).unwrap()
    );
}

#[test]
fn assignment_keeps_labels_and_undo_respects_closed_sessions() {
    let host = Host::new();

    for name in ["Work", "Home", "Review"] {
        host.run(&["session", "new", name]);
    }

    let tab = |name| host.json::<WindowView>(&["window", "new", "--session", name]);
    let a = tab("Work");
    let b = tab("Home");
    let c = tab("Review");
    host.run(&["window", "rename", &b.id.to_string(), "Tab 2"]);
    host.run(&["window", "rename", &c.id.to_string(), "Tab 2"]);

    let result = host.run(&[
        "window",
        "session",
        "Review",
        &b.id.to_string(),
        &a.id.to_string(),
    ]);
    let assigned: Vec<WindowView> = result
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();

    assert_eq!(assigned.len(), 2);
    assert_eq!(assigned[0].id, a.id);
    assert_eq!(assigned[0].layout.name, "Tab 2");
    assert_eq!(assigned[1].id, b.id);
    assert_eq!(assigned[1].layout.name, "Tab 2");
    assert!(assigned.iter().all(|entry| entry.session == c.session));

    host.run(&["window", "session", "--none", &b.id.to_string()]);
    let saved = fixture::observe(&host.socket)().1;
    let close = close_id();
    let undo = || {
        fixture::workspace_tabs(
            &host.socket,
            &ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Selection(close),
            }),
        )
    };

    fixture::workspace_tabs(
        &host.socket,
        &ApiRequest::Window(WindowRequest::Close {
            guard: WindowCloseGuard::Selection,
            at: host.version(),
            selection: vec![b.id, a.id],
            client: None,
            close,
        }),
    )
    .unwrap();

    host.run(&["session", "close", "Review"]);
    assert!(undo().unwrap_err().contains("Restore session"));
    assert_eq!(fixture::observe(&host.socket)().1.len(), 0);

    host.run(&["session", "undo", "Review"]);
    let mut restored = undo().unwrap();
    restored.sort_by_key(|entry| entry.session.is_none());
    let closed: Vec<_> = saved
        .iter()
        .filter(|entry| [&a.id, &b.id].contains(&&entry.id))
        .cloned()
        .collect();
    assert_eq!(restored, closed);
    assert_eq!(fixture::observe(&host.socket)().1, saved);
    let mut replayed = undo().unwrap();
    replayed.sort_by_key(|entry| entry.session.is_none());
    assert_eq!(replayed, restored);
}

#[test]
fn session_assignment_keeps_matching_labels_across_undo() {
    let host = Host::new();
    let [first, second, reserved] = ["Work", "Home", "Review"].map(|name| {
        host.run(&["session", "new", name]);
        host.json::<WindowView>(&["window", "new", "--session", name])
    });
    host.run(&["window", "close", &reserved.id.to_string()]);

    let request = ApiRequest::Window(WindowRequest::Transfer {
        selection: vec![second.id, first.id],
        session: reserved.session,
    });
    let before = fixture::observe(&host.socket)().0.version.revision;
    let assigned = fixture::workspace_tabs(&host.socket, &request).unwrap();
    let (after, visible) = fixture::observe(&host.socket)();

    assert_eq!(after.version.revision, before + 1);
    assert_eq!(assigned, visible);
    assert_eq!(assigned[0].id, first.id);
    assert_eq!(assigned[0].layout.name, "Tab 2");
    assert_eq!(assigned[1].id, second.id);
    assert_eq!(assigned[1].layout.name, "Tab 2");

    let retry = fixture::workspace_tabs(&host.socket, &request).unwrap();
    assert_eq!(retry, assigned);
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        after.version.revision
    );

    let restored = host.undo(&["window", "undo", &reserved.id.to_string()]);
    assert_eq!(restored, reserved);
}

#[test]
fn placing_a_detached_shell_and_assigning_it_uses_one_tab_slot() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.lua"),
        "return { workspace = { max_tabs = 1 } }",
    )
    .unwrap();
    let host = Host::start(runtime);
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let id = window_id();
    let tab = tabs::shared("Shell", &["main"], TiledLayout::Pane { pane: 0 })
        .map_blocks(|name| host.process(&name));
    host.tab(&ApiRequest::Window(WindowRequest::Create {
        id,
        layout: tab,
        before: None,
    }));
    let owned = host.tab(&ApiRequest::Window(WindowRequest::Transfer {
        selection: vec![id],
        session: Some(session.id),
    }));
    assert_eq!(owned.id, id);
    assert_eq!(owned.session.as_ref(), Some(&session.id));
    host.reject(&fixture::new_tab(window_id()));
    assert_eq!(host.json::<WindowView>(&["window", "list"]), owned);
}

#[test]
fn rejected_edits_preserve_visibility_and_undo() {
    let runtime = fixture::private_runtime();
    let (_host, socket) = fixture::spawn_host(runtime.path(), true);
    let a = create(&socket);
    let b = create(&socket);
    let review: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Review"]);
    let main = window_id();
    fixture::workspace_tabs(
        &socket,
        &ApiRequest::Window(WindowRequest::Create {
            id: main,
            layout: tabs::shared("Main", &["main"], TiledLayout::Pane { pane: 0 })
                .map_blocks(|name| fixture::process(&socket, &name)),
            before: Some(a.id),
        }),
    )
    .unwrap();
    let (before, expected) = fixture::observe(&socket)();
    let close = close_id();
    let request = |change| fixture::workspace_tabs(&socket, &ApiRequest::Window(change));
    let hide = |selection| WindowRequest::Close {
        guard: WindowCloseGuard::Selection,
        at: before.version,
        selection,
        client: None,
        close,
    };
    let selected = || vec![main, b.id];
    let undo = || {
        fixture::workspace_tabs(
            &socket,
            &ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Selection(close),
            }),
        )
    };

    let unchanged = || {
        let (after, tabs) = fixture::observe(&socket)();
        assert_eq!(after.version.revision, before.version.revision);
        assert_eq!(tabs, expected);
        assert_eq!(after.terminals.len(), before.terminals.len());
        undo().unwrap_err();
    };

    for ids in [
        vec![],
        vec![window_id()],
        vec![main, window_id()],
        vec![main, main],
    ] {
        request(hide(ids)).unwrap_err();
        unchanged();
    }

    for before in [window_id(), b.id] {
        request(WindowRequest::Move {
            selection: selected(),
            before: Some(before),
        })
        .unwrap_err();
        unchanged();
    }

    let db = Connection::open(runtime.path().join("kade/resume.sqlite3")).unwrap();
    let reject = "CREATE TRIGGER fail_save BEFORE UPDATE ON workspaces
                  BEGIN SELECT RAISE(ABORT, 'tab selection storage failure'); END;";
    let permit = "DROP TRIGGER fail_save";

    db.execute_batch(reject).unwrap();
    for edit in [
        hide(selected()),
        WindowRequest::Transfer {
            selection: selected(),
            session: Some(review.id),
        },
        WindowRequest::Move {
            selection: selected(),
            before: Some(a.id),
        },
    ] {
        let error = request(edit).unwrap_err();
        assert!(error.contains("tab selection storage failure"), "{error}");
        unchanged();
    }

    db.execute_batch(permit).unwrap();
    request(hide(selected())).unwrap();
    assert_eq!(fixture::observe(&socket)().1, slice::from_ref(&a));
    request(hide(vec![a.id])).unwrap_err();

    db.execute_batch(reject).unwrap();
    undo().unwrap_err();
    assert_eq!(fixture::observe(&socket)().1, slice::from_ref(&a));
    db.execute_batch(permit).unwrap();

    let restored = undo().unwrap();
    assert_eq!(restored[0].id, main);
    assert_eq!(restored[0], expected[0]);
    assert_eq!(fixture::observe(&socket)().1, [restored[0].clone(), a, b]);
}

#[test]
fn undo_only_restores_surviving_shells() {
    let host = Host::new();
    let a = create(&host.socket);
    let b = create(&host.socket);
    let close = close_id();

    let marker = host.path("exit");
    let script = format!(
        "while [ ! -e '{}' ]; do sleep .02; done; exit",
        marker.display()
    );
    let shell = host.name(a.layout.blocks[0]);
    host.run(&["send", "--submit", &shell, &script]);

    fixture::workspace_tabs(
        &host.socket,
        &ApiRequest::Window(WindowRequest::Close {
            guard: WindowCloseGuard::Selection,
            at: host.version(),
            selection: vec![b.id, a.id],
            client: None,
            close,
        }),
    )
    .unwrap();

    fs::write(&marker, "").unwrap();
    fixture::wait_for("closed shell to exit", || {
        (!host.run(&["terminals"]).contains(&shell)).then_some(())
    });

    assert_eq!(
        fixture::workspace_tabs(
            &host.socket,
            &ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Selection(close)
            })
        )
        .unwrap(),
        [activated(b.clone())]
    );
    assert_eq!(fixture::observe(&host.socket)().1, [activated(b)]);
}

#[test]
fn batch_edits_and_individual_edits_use_the_same_message_framing() {
    let host = Host::new();
    let a = create(&host.socket);
    let b = create(&host.socket);
    let large = |command: &ApiRequest| {
        let mut stream = UnixStream::connect(&host.socket).unwrap();
        let mut bytes = serde_json::to_vec(command).unwrap();
        bytes.resize(2 * frame::FRAME_LIMIT + 3, b' ');
        frame::write_message(&mut stream, COMMAND, &bytes).unwrap();
        stream
    };

    let mut moved = large(&ApiRequest::Window(WindowRequest::Move {
        selection: vec![a.id],
        before: None,
    }));
    assert_eq!(frame::read_frame(&mut moved).unwrap(), (b'x', Vec::new()));
    assert_eq!(fixture::observe(&host.socket)().1, [b.clone(), a.clone()]);
    let request = fixture::close_tab(&host.socket, a.id);
    let receipt = fixture::read_close_receipt(large(&request)).unwrap();
    let ApiRequest::Window(WindowRequest::Close { close, .. }) = request else {
        unreachable!()
    };
    assert_eq!(receipt.close, close);
    assert_eq!(receipt.version, host.version());
    assert_eq!(fixture::observe(&host.socket)().1, [activated(b)]);
}

#[test]
fn lean_selection_traces() {
    let host = Host::new();
    let mut tabs: Vec<_> = (0..4).map(|_| create(&host.socket)).collect();

    for trace in include_str!("../fixtures/tab-selection.tsv").lines() {
        let [selected, gap, moved, visible, affected, active]: [&str; 6] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let indices = |value: &str| {
            value
                .bytes()
                .filter(|&b| b != b'-')
                .map(|digit| usize::from(digit - b'0'))
                .collect::<Vec<_>>()
        };
        let entries = |text: &str| {
            indices(text)
                .into_iter()
                .map(|index| tabs[index].clone())
                .collect::<Vec<_>>()
        };

        let gap: usize = gap.parse().unwrap();
        let range = window_move_range(
            tabs.len(),
            &indices(selected),
            (gap != tabs.len()).then_some(gap),
        );
        assert_eq!(
            range.ok().map(Iterator::collect::<Vec<_>>),
            (affected != "!").then(|| indices(affected)),
            "{trace}"
        );

        let selected = entries(selected);
        let ids: Vec<_> = selected.iter().rev().map(|entry| entry.id).collect();
        let before = match gap.cmp(&tabs.len()) {
            Ordering::Less => Some(tabs[gap].id),
            Ordering::Equal => None,
            Ordering::Greater => Some(window_id()),
        };

        let result = fixture::workspace_tabs(
            &host.socket,
            &ApiRequest::Window(WindowRequest::Move {
                selection: ids.clone(),
                before,
            }),
        );
        assert_eq!(result.is_err(), moved == "!", "{trace}, {result:?}");
        let expected = if moved == "!" {
            tabs.clone()
        } else {
            entries(moved)
        };
        let current = fixture::observe(&host.socket)().1;
        assert_eq!(current, expected, "{trace}");

        if gap == tabs.len() && !ids.is_empty() {
            let close = close_id();
            fixture::workspace_tabs(
                &host.socket,
                &ApiRequest::Window(WindowRequest::Close {
                    guard: WindowCloseGuard::Selection,
                    at: host.version(),
                    selection: ids,
                    client: None,
                    close,
                }),
            )
            .unwrap();
            let mut remaining = entries(visible);
            let active = indices(active).first().map(|&index| tabs[index].id);
            for window in &mut remaining {
                window.focus.is_active = Some(window.id) == active;
            }
            assert_eq!(fixture::observe(&host.socket)().1, remaining, "{trace}");
            let restored = fixture::workspace_tabs(
                &host.socket,
                &ApiRequest::Client(ClientRequest::UndoClose {
                    client: None,
                    target: CloseTarget::Selection(close),
                }),
            )
            .unwrap();
            assert_eq!(restored, selected, "{trace}");
            assert_eq!(fixture::observe(&host.socket)().1, current, "{trace}");
        }

        tabs = current;
    }
}

fn block_edits(db: &Connection) {
    db.execute_batch(
        "CREATE TRIGGER reject_edit BEFORE UPDATE OF snapshot ON workspaces
         BEGIN SELECT RAISE(ABORT, 'failed workspace edit'); END;",
    )
    .unwrap();
}

fn three_panes(socket: &Path) -> WindowView {
    let tab = create(socket);
    let id = tab.id.to_string();
    let split: WindowView = fixture::json(
        socket,
        &[
            "window",
            "split",
            &id,
            &tab.layout.blocks[0].to_string(),
            "down",
        ],
    );
    fixture::json(
        socket,
        &[
            "window",
            "split",
            &id,
            &split.layout.blocks[1].to_string(),
            "right",
        ],
    )
}

#[test]
fn lean_pane_selection() {
    let host = Host::persistent();
    let tab = three_panes(&host.socket);
    for line in include_str!("../fixtures/pane-selection.tsv").lines() {
        replay_pane_close(&host, &tab, line);
    }
}

fn positions(ids: &str) -> impl Iterator<Item = usize> + '_ {
    ids.bytes()
        .filter(|&b| b != b'-')
        .map(|b| usize::from(b - b'a'))
}

fn pane_targets(tab: &WindowView, initial: &Catalog, ids: &str) -> Vec<ProcessRef> {
    positions(ids)
        .map(|i| {
            tab.layout
                .blocks
                .get(i)
                .and_then(|&block| initial.terminal(block))
                .map_or_else(fixture::stale_process, |pane| {
                    pane.process(initial.version.epoch)
                })
        })
        .collect()
}

fn replay_pane_close(host: &Host, tab: &WindowView, line: &str) {
    let socket = &host.socket;
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let [ids, saved, revision, visible, hidden, restored] =
        line.split('\t').collect::<Vec<_>>().try_into().unwrap();
    let (initial, original) = fixture::observe(socket)();
    let blocks = |ids: &str| {
        positions(ids)
            .map(|i| tab.layout.blocks[i])
            .collect::<Vec<_>>()
    };
    let targets = pane_targets(tab, &initial, ids);
    let close = close_id();
    let request = |terminals| {
        fixture::workspace_tabs(
            socket,
            &ApiRequest::Window(WindowRequest::CloseBlocks {
                at: initial.version,
                client: None,
                source: tab.id,
                terminals,
                close,
            }),
        )
    };
    let undo = || {
        fixture::workspace_tabs(
            socket,
            &ApiRequest::Client(ClientRequest::UndoClose {
                client: None,
                target: CloseTarget::Blocks(close),
            }),
        )
    };
    let before = initial.version.revision;
    if saved == "false" {
        block_edits(&db);
    }
    let result = request(targets.clone());
    if saved == "false" {
        db.execute_batch("DROP TRIGGER reject_edit").unwrap();
    }
    let delta = revision.parse::<u64>().unwrap();
    assert_eq!(result.is_ok(), delta == 1, "{line}: {result:?}");
    if delta == 1 {
        let receipt = result.unwrap();
        assert!(receipt.is_empty(), "{line}");
        assert_eq!(
            request(targets.into_iter().rev().collect()).unwrap(),
            receipt
        );

        let second = initial.terminal(tab.layout.blocks[1]).unwrap();
        request(vec![second.process(initial.version.epoch)]).unwrap_err();
        block_edits(&db);
        undo().unwrap_err();
        db.execute_batch("DROP TRIGGER reject_edit").unwrap();
    } else {
        undo().unwrap_err();
    }
    let (current, tabs) = fixture::observe(socket)();
    assert_eq!(current.version.revision, before + delta, "{line}");
    assert_eq!(
        tabs.iter()
            .flat_map(|t| t.layout.blocks.clone())
            .collect::<Vec<_>>(),
        blocks(visible),
        "{line}"
    );
    let absent = tab
        .layout
        .blocks
        .iter()
        .copied()
        .filter(|&block| current.terminal(block).is_none())
        .collect::<Vec<_>>();
    assert_eq!(absent, blocks(hidden), "{line}");
    check_saved_edits(&db, &current.sessions, &tabs, line);
    if delta == 1 {
        assert_eq!(undo().unwrap(), slice::from_ref(tab), "{line}");
        assert_eq!(undo().unwrap(), slice::from_ref(tab), "{line}");
    }
    let (after, tabs) = fixture::observe(socket)();
    assert_eq!(after.version.revision, before + 2 * delta, "{line}");
    assert_eq!(after.terminals, initial.terminals, "{line}");
    assert_eq!(tabs, original, "{line}");
    let restored_panes = after
        .terminals
        .iter()
        .filter(|pane| tab.layout.blocks.contains(&pane.block_id))
        .map(|pane| pane.block_id)
        .collect::<Vec<_>>();
    assert_eq!(restored_panes, blocks(restored), "{line}");
    check_saved_edits(&db, &after.sessions, &tabs, line);
}

#[test]
fn pane_close_rejects_duplicates_and_retries_only_the_original_owner() {
    let host = Host::new();
    let tab = three_panes(&host.socket);
    let (initial, _) = fixture::observe(&host.socket)();
    let close = close_id();
    let pane = initial.terminal(tab.layout.blocks[0]).unwrap();
    let process = pane.process(initial.version.epoch);
    let request = |source, terminals| {
        ApiRequest::Window(WindowRequest::CloseBlocks {
            at: initial.version,
            client: None,
            source,
            terminals,
            close,
        })
    };
    host.reject(&request(tab.id, vec![process, process]));
    assert_eq!(fixture::observe(&host.socket)().0.version, initial.version);
    let same = request(tab.id, vec![process]);
    host.edit(&same);
    host.edit(&same);
    host.reject(&request(window_id(), vec![process]));
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        initial.version.revision + 1
    );
    assert_eq!(
        host.tab(&ApiRequest::Client(ClientRequest::UndoClose {
            client: None,
            target: CloseTarget::Blocks(close)
        })),
        tab
    );
}

#[test]
fn pane_undo_preserves_order_after_a_hidden_or_visible_shell_exits() {
    for (hidden, exit) in [(2, 0), (1, 1)] {
        let host = Host::new();
        let mut tab = three_panes(&host.socket);
        let marker = host.path("exit");
        let script = format!(
            "while [ ! -e '{}' ]; do sleep .02; done; exit",
            marker.display()
        );
        let (catalog, _) = fixture::observe(&host.socket)();
        let exited = tab.layout.blocks[exit];
        let name = &catalog.terminal(exited).unwrap().name;
        host.run(&["send", "--submit", name, &script]);
        let close = close_id();
        host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
            at: host.version(),
            client: None,
            source: tab.id,
            terminals: tab.layout.blocks[..hidden]
                .iter()
                .map(|&block| {
                    catalog
                        .terminal(block)
                        .unwrap()
                        .process(catalog.version.epoch)
                })
                .collect(),
            close,
        }));
        fs::write(&marker, "").unwrap();
        fixture::wait_for("pane to exit", || {
            (!host.run(&["terminals"]).contains(name.as_str())).then_some(())
        });
        tab.layout = tab.layout.visible(|p| *p != exited).unwrap();
        if tab.focus.focused_block_id == exited {
            tab.focus.focused_block_id = fixture::catalog_tab(&host.socket, tab.id)
                .expect("the visible pane survived")
                .focus
                .focused_block_id;
        }
        let undo = ApiRequest::Client(ClientRequest::UndoClose {
            client: None,
            target: CloseTarget::Blocks(close),
        });
        assert_eq!(host.tab(&undo), tab);
        assert_eq!(host.tab(&undo), tab);
    }
}

#[test]
fn pane_undo_keeps_the_group_when_a_swap_replaces_one_of_its_panes() {
    let host = Host::new();
    let mut tab = three_panes(&host.socket);
    let other = create(&host.socket);
    let [closed, _, outgoing] = tab.layout.blocks[..] else {
        panic!("expected three panes");
    };
    let incoming = other.layout.blocks[0];
    let name = host.name(closed);
    let before = host.process(&name);
    host.run(&["block", "close", &name]);
    host.run(&["block", "swap", &host.name(outgoing), &host.name(incoming)]);

    let restored = host.undo(&["undo"]);
    tab.layout.blocks[2] = incoming;
    assert_eq!(restored.id, tab.id);
    assert_eq!(restored.layout, tab.layout);
    assert_eq!(host.process(&name), before);
    let (_, windows) = fixture::observe(&host.socket)();
    let swapped = windows.iter().find(|w| w.id == other.id).unwrap();
    assert_eq!(swapped.layout.blocks, [outgoing]);
}

#[test]
fn pane_undo_restores_its_divider_and_keeps_the_live_divider_and_focus() {
    let host = Host::new();
    let tab = three_panes(&host.socket);
    let id = tab.id.to_string();
    let [top, closed, neighbor] = tab.layout.blocks[..] else {
        panic!("expected three panes");
    };
    let [top, closed, neighbor] = [top, closed, neighbor].map(|pane| host.name(pane));
    let process = host.process(&closed);
    let pid = tabs::pid(&host.socket, &closed);

    host.run(&["window", "resize-divider", &id, &closed, &neighbor, "70"]);
    host.run(&["block", "close", &closed]);
    host.run(&["window", "resize-divider", &id, &top, &neighbor, "35"]);
    host.run(&["block", "focus", &neighbor, "--zoom"]);

    let restored = host.undo(&["undo"]);
    assert_eq!(host.process(&closed), process);
    assert_eq!(tabs::pid(&host.socket, &closed), pid);
    assert_eq!(
        restored.focus.zoomed_block_id,
        Some(host.process(&neighbor).block)
    );
    assert_eq!(
        restored.layout.blocks,
        host.blocks([&top, &neighbor, &closed])
    );
    assert_eq!(
        serde_json::to_value(&restored.layout.tree).unwrap(),
        json!({
            "k": "s", "d": "y", "r": 0.35,
            "a": {"k": "p", "i": 0},
            "b": {
                "k": "s", "d": "x", "r": 0.7,
                "a": {"k": "p", "i": 2},
                "b": {"k": "p", "i": 1}
            }
        })
    );
}

#[test]
fn pane_undo_restores_floating_layers_after_a_split_and_keeps_the_new_layer() {
    let host = Host::new();
    let tab = three_panes(&host.socket);
    let id = tab.id.to_string();
    let [top, first, second] = tab.layout.blocks[..] else {
        panic!("expected three panes");
    };
    let [top, first, second] = [top, first, second].map(|pane| host.name(pane));
    let bounds = FloatingBounds {
        x: 40,
        y: 50,
        width: 400,
        height: 300,
    };
    let layer = |edit| {
        host.edit(&ApiRequest::Window(WindowRequest::Layer {
            id: tab.id,
            edit,
        }));
    };
    for pane in [&first, &second] {
        layer(FloatingEdit::Float {
            pane: host.process(pane),
            bounds,
        });
    }
    layer(FloatingEdit::Minimize {
        pane: host.process(&first),
    });
    host.run(&["block", "close", &first, &second]);
    let split: WindowView = host.json(&["window", "split", &id, &top, "right"]);
    let new = host.process(&host.name(split.layout.blocks[1]));
    let new_bounds = FloatingBounds { x: 200, ..bounds };
    layer(FloatingEdit::Float {
        pane: new,
        bounds: new_bounds,
    });

    let restored = host.undo(&["undo"]);
    let layers: Vec<_> = restored
        .layout
        .floating
        .iter()
        .map(|group| {
            let pane = restored.layout.blocks[usize::from(group.pane)];
            (pane, group.bounds, group.minimized)
        })
        .collect();
    assert_eq!(
        layers,
        [
            (host.process(&first).block, bounds, true),
            (host.process(&second).block, bounds, false),
            (new.block, new_bounds, false),
        ]
    );
    assert_eq!(
        serde_json::to_value(&restored.layout.tree).unwrap(),
        json!({
            "k": "s", "d": "x", "r": 0.5, "e": true,
            "a": {
                "k": "s", "d": "y", "r": 0.5, "e": true,
                "a": {"k": "p", "i": 0},
                "b": {
                    "k": "s", "d": "x", "r": 0.5, "e": true,
                    "a": {"k": "p", "i": 2},
                    "b": {"k": "p", "i": 3}
                }
            },
            "b": {"k": "p", "i": 1}
        })
    );
}

fn check_saved_edits(db: &Connection, sessions: &[SessionView], tabs: &[WindowView], line: &str) {
    let snapshot: String = db
        .query_row("SELECT snapshot FROM workspaces", [], |row| row.get(0))
        .unwrap();
    let saved: Value = serde_json::from_str(&snapshot).unwrap();

    assert_eq!(saved["sessions"], json!(sessions), "{line}");
    assert_eq!(saved["windows"], json!(tabs), "{line}");
}

fn window_pids(socket: &Path, tab: &WindowView) -> Vec<String> {
    let (catalog, _) = fixture::observe(socket)();
    tab.layout
        .blocks
        .iter()
        .map(|&block| tabs::pid(socket, &catalog.terminal(block).unwrap().name))
        .collect()
}

#[test]
fn lean_session_edits_publish_only_after_storage_succeeds() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let work: SessionCreateReceipt = fixture::json(&socket, &["session", "new", "Work"]);
    let tab: WindowView = fixture::json(&socket, &["window", "new", "--session", "Work"]);
    let id = tab.id.to_string();
    let tab: WindowView = fixture::json(
        &socket,
        &[
            "window",
            "split",
            &id,
            &tab.layout.blocks[0].to_string(),
            "down",
        ],
    );

    let pids = || window_pids(&socket, &tab);
    let owners = pids();
    let initial = fixture::observe(&socket)().0.version.revision;

    let db = Connection::open(runtime.path().join("kade/resume.sqlite3")).unwrap();
    let work_id = work.id.to_string();
    let mut empty = String::new();
    let mut steps = 0;

    for line in include_str!("../fixtures/session-edit.tsv").lines() {
        let [edit, commit, revision, names, visible] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let args: &[&str] = match edit {
            "create" => &["new", "Empty"],
            "create-with-windows" => &["new", "Tools", "--window", "{}", "--window", "{}"],
            "rename" => &["rename", &work_id, "Build"],
            "order" => &["order", &empty, "--before", &work_id],
            "close" => &["close", &work_id],
            "undo" => &["undo", &work_id],
            "delete" => &["delete", &empty],
            _ => panic!("Unknown edit {line}"),
        };

        if commit == "false" {
            block_edits(&db);
        }

        let output = fixture::cli(&socket)
            .arg("session")
            .args(args)
            .output()
            .unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.success(), commit == "true", "{line} {error}");
        if commit == "false" {
            assert!(error.contains("failed workspace edit"), "{line} {error}");
            db.execute_batch("DROP TRIGGER reject_edit").unwrap();
        } else if edit == "create" {
            empty = serde_json::from_slice::<SessionCreateReceipt>(&output.stdout)
                .unwrap()
                .id
                .to_string();
        }

        let (catalog, tabs) = fixture::observe(&socket)();
        let sessions = catalog.sessions;
        assert_eq!(
            catalog.version.revision - initial,
            revision.parse::<u64>().unwrap(),
            "{line}"
        );
        assert_eq!(
            sessions
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(","),
            names,
            "{line}"
        );

        assert_eq!(tabs.len(), visible.parse::<usize>().unwrap(), "{line}");
        assert_eq!(
            catalog.terminals.len(),
            1 + tabs
                .iter()
                .map(|window| window.layout.blocks.len())
                .sum::<usize>(),
            "{line}"
        );
        if !tabs.is_empty() {
            assert_eq!(tabs.first(), Some(&tab));
            assert_eq!(owners, pids());
        }

        check_saved_edits(&db, &sessions, &tabs, line);
        steps += 1;
    }

    assert_eq!(steps, 14);

    let (before, windows) = fixture::observe(&socket)();
    host.crash();
    let (_restarted, socket) = fixture::spawn_host(runtime.path(), true);
    let (catalog, restored) = fixture::observe(&socket)();
    assert_eq!(catalog.sessions, before.sessions);
    assert_eq!(restored, windows);
}

#[test]
fn retrying_a_session_change_needs_no_save_or_revision() {
    let host = Host::persistent();
    let first: SessionCreateReceipt = host.json(&["session", "new", "First"]);
    let last: SessionCreateReceipt = host.json(&["session", "new", "Last"]);
    let rename = ApiRequest::Session(SessionRequest::Rename {
        id: first.id,
        name: "Build".into(),
    });
    let reorder = ApiRequest::Session(SessionRequest::Move {
        id: last.id,
        before: Some(first.id),
    });
    host.edit(&rename);
    host.edit(&reorder);
    let (before, _) = fixture::observe(&host.socket)();
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    block_edits(&db);

    host.edit(&rename);
    host.edit(&reorder);
    host.reject(&ApiRequest::Session(SessionRequest::Move {
        id: last.id,
        before: None,
    }));
    let (after, _) = fixture::observe(&host.socket)();
    assert_eq!(after.sessions, before.sessions);
    assert_eq!(after.version, before.version);
    db.execute_batch("DROP TRIGGER reject_edit").unwrap();
}

#[test]
fn a_transfer_moves_live_and_held_shells_to_the_same_session() {
    let host = Host::persistent();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Build"]);
    let window = three_panes(&host.socket);
    let before = fixture::observe(&host.socket)().0;
    let close = close_id();
    host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
        at: before.version,
        source: window.id,
        terminals: pane_targets(&window, &before, "ac"),
        client: None,
        close,
    }));
    let transfer = ApiRequest::Window(WindowRequest::Transfer {
        selection: vec![window.id],
        session: Some(session.id),
    });
    let moved = host.tab(&transfer);
    let (catalog, _) = fixture::observe(&host.socket)();
    assert_eq!(
        catalog.terminal(window.layout.blocks[1]).unwrap().session,
        Some(session.id)
    );
    assert_eq!(host.tab(&transfer), moved);
    assert_eq!(fixture::observe(&host.socket)().0.version, catalog.version);

    host.edit(&ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Blocks(close),
    }));
    let check_scope = |host: &Host| {
        let (catalog, windows) = fixture::observe(&host.socket)();
        let tab = windows.iter().find(|entry| entry.id == window.id).unwrap();
        assert_eq!(tab.layout, window.layout);
        assert_eq!(tab.session, Some(session.id));
        for &block in &window.layout.blocks {
            assert_eq!(catalog.terminal(block).unwrap().session, Some(session.id));
        }
        catalog
    };
    let restored = check_scope(&host);
    for &block in &window.layout.blocks {
        assert_eq!(
            before.terminal(block).unwrap().process_id,
            restored.terminal(block).unwrap().process_id
        );
    }
    check_scope(&host.restart());
}

#[test]
fn a_move_requires_an_anchor_in_a_selected_session() {
    let host = Host::new();
    let [first, last] = [(); 2].map(|()| create(&host.socket).id);
    host.run(&["session", "new", "Work"]);
    let work: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let observe = || {
        let (catalog, windows) = fixture::observe(&host.socket)();
        (catalog.version, windows)
    };
    let initial = observe();
    for (source, anchor) in [(first, work.id), (work.id, last)] {
        let output = host
            .command()
            .args([
                "window",
                "move",
                &source.to_string(),
                "--before",
                &anchor.to_string(),
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains(&anchor.to_string())
        );
        host.reject(&ApiRequest::Window(WindowRequest::Move {
            selection: vec![source],
            before: Some(anchor),
        }));
        assert_eq!(observe(), initial);
    }
    host.run(&[
        "window",
        "move",
        &last.to_string(),
        "--before",
        &first.to_string(),
    ]);
    let (_, reordered) = observe();
    let ungrouped: Vec<_> = reordered
        .iter()
        .filter(|tab| tab.session.is_none())
        .map(|tab| tab.id)
        .collect();
    assert_eq!(ungrouped, [last, first]);
}

#[test]
fn a_move_across_sessions_keeps_the_selected_windows_in_catalog_order() {
    let host = Host::persistent();
    for name in ["A", "B"] {
        host.run(&["session", "new", name]);
    }
    let [anchor, other, last] = ["A", "B", "A"].map(|session| {
        let window: WindowView = host.json(&["window", "new", "--session", session]);
        window.id
    });
    let ids = |host: &Host| {
        fixture::observe(&host.socket)()
            .1
            .iter()
            .map(|window| window.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&host), [anchor, last, other]);
    host.run(&[
        "window",
        "move",
        &other.to_string(),
        &last.to_string(),
        "--before",
        &anchor.to_string(),
    ]);
    assert_eq!(ids(&host), [last, anchor, other]);
    host.run(&["window", "session", "A", &other.to_string()]);
    assert_eq!(ids(&host), [last, other, anchor]);
    assert_eq!(ids(&host.restart()), [last, other, anchor]);
}

#[test]
fn transfer_keeps_interleaved_window_order_across_undo_and_restart() {
    let host = Host::persistent();
    for name in ["A", "B"] {
        host.run(&["session", "new", name]);
    }
    let [first, middle, last] = ["A", "B", "A"].map(|session| {
        let window: WindowView = host.json(&["window", "new", "--session", session]);
        window.id
    });
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    let (original, initial) = fixture::observe(&host.socket)();
    let [a, b]: [SessionView; 2] = original.sessions.try_into().unwrap();
    let ids = |windows: &[WindowView]| windows.iter().map(|entry| entry.id).collect::<Vec<_>>();
    assert_eq!(ids(&initial), [first, last, middle]);
    let global = [initial[0].clone(), initial[2].clone(), initial[1].clone()];
    check_saved_edits(&db, &[a.clone(), b.clone()], &global, "interleaved windows");

    let snapshot = || {
        db.query_row("SELECT snapshot FROM workspaces", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    let reject = |args: &[&str]| {
        let saved = snapshot();
        let (before, windows) = fixture::observe(&host.socket)();
        let mut command = host.command();
        block_edits(&db);
        let output = command.args(args).output().unwrap();
        assert!(!output.status.success(), "{args:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("failed workspace edit"), "{args:?} {error}");
        let (after, visible) = fixture::observe(&host.socket)();
        assert_eq!(after.version, before.version);
        assert_eq!(after.sessions, before.sessions);
        assert_eq!(after.terminals, before.terminals);
        assert_eq!(visible, windows);
        assert_eq!(snapshot(), saved);
        db.execute_batch("DROP TRIGGER reject_edit").unwrap();
    };

    let rename = ["session", "rename", "A", "Build"];
    reject(&rename);
    host.run(&rename);
    let named = SessionView {
        name: "Build".into(),
        ..a
    };
    let middle = middle.to_string();
    let transfer = ["window", "session", "Build", &middle];
    reject(&transfer);
    host.run(&transfer);

    let (transferred, windows) = fixture::observe(&host.socket)();
    assert_eq!(transferred.sessions, [named.clone(), b.clone()]);
    let [first, moved, last] = windows.as_slice() else {
        panic!("expected three transferred windows");
    };
    assert_eq!(moved.id.to_string(), middle);
    assert_eq!(first.id, initial[0].id);
    assert_eq!(last.id, initial[1].id);
    assert!(
        windows
            .iter()
            .all(|window| window.session == Some(named.id))
    );
    check_saved_edits(&db, &transferred.sessions, &windows, "transfer");

    host.run(&["window", "close", &middle]);
    assert_eq!(
        ids(&fixture::observe(&host.socket)().1),
        [first.id, last.id]
    );
    host.run(&["undo"]);
    assert_eq!(fixture::observe(&host.socket)().1, windows);

    let close = ["session", "close", "Build"];
    reject(&close);
    host.run(&close);
    let (closed, visible) = fixture::observe(&host.socket)();
    assert_eq!(closed.sessions, [b]);
    assert_eq!(visible, Vec::<WindowView>::new());

    let undo = ["session", "undo", "Build"];
    reject(&undo);
    host.run(&undo);
    let (restored, visible) = fixture::observe(&host.socket)();
    assert_eq!(restored.sessions, transferred.sessions);
    assert_eq!(restored.terminals, transferred.terminals);
    assert_eq!(visible, windows);
    drop(db);

    let restarted = host.restart();
    let (catalog, visible) = fixture::observe(&restarted.socket)();
    assert_eq!(catalog.sessions, restored.sessions);
    assert_eq!(visible, windows);
}
