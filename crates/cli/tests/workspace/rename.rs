//! Pane names change independently of the terminal and its placement.

use crate::fixture::{self, Host};
use crate::tabs;

use kade_protocol::api::catalog::Catalog;
use kade_protocol::api::framing;
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use kade_protocol::api::window::WindowView;
use rusqlite::Connection;
use std::os::unix::net::UnixStream;

fn saved_label(db: &Connection, pane: &str) -> Option<String> {
    db.query_row(
        "SELECT json_extract(value, '$.label') FROM workspaces, json_each(snapshot, '$.shells')
         WHERE json_extract(value, '$.name') = ?1",
        [pane],
        |row| row.get(0),
    )
    .unwrap()
}

fn label<'a>(catalog: &'a Catalog, pane: &str) -> Option<&'a str> {
    catalog
        .terminals
        .iter()
        .find(|p| p.name == pane)
        .unwrap()
        .label
        .as_deref()
}

#[test]
fn cli_and_lua_rename_the_same_running_shell_for_both_subscribers() {
    let host = Host::persistent();
    let tab: WindowView = host.json(&["window", "new", "--focus"]);
    let pane = &host.name(tab.layout.blocks[0]);
    host.run(&[
        "window",
        "split",
        &tab.id.to_string(),
        pane,
        "down",
        "--percent",
        "30",
        "--focus=false",
    ]);

    let mut first = fixture::observe(&host.socket);
    let mut second = fixture::observe(&host.socket);
    let (before, tabs) = first();
    assert_eq!(second().0.version.revision, before.version.revision);
    let focus = before.focus.as_ref().unwrap();
    assert_eq!(focus.block_id, before.process(pane).unwrap().block);

    let pid = tabs::pid(&host.socket, pane);
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();

    let mut check = |change: u64, name: Option<&str>| {
        for (catalog, current) in [first(), second()] {
            assert_eq!(catalog.version.revision, before.version.revision + change);
            assert_eq!(catalog.version.epoch, before.version.epoch);
            assert_eq!(label(&catalog, pane), name);
            let request = catalog.focus.unwrap();
            assert_eq!(request.block_id, focus.block_id);
            assert_eq!(request.revision, focus.revision);
            assert_eq!(current, tabs);
        }
        assert_eq!(saved_label(&db, pane).as_deref(), name);
        assert_eq!(tabs::pid(&host.socket, pane), pid);
    };

    host.run(&["block", "rename", pane, "Review"]);
    check(1, Some("Review"));

    let rename = |fields: &str| {
        let script = format!(
            "kade.request {{op='block.rename',terminal=kade.request({{op='terminal.resolve',name=kade.args[1]}}).records[1].process{fields}}}"
        );
        host.run(&["lua", "-e", &script, pane]);
    };
    rename(",label='Review'");
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        before.version.revision + 1
    );
    rename("");
    check(2, None);

    rename(",label='Build'");
    check(3, Some("Build"));
    host.run(&["block", "rename", pane, ""]);
    check(4, None);
}

#[test]
fn a_rejected_rename_preserves_the_saved_label_and_publishes_no_revision() {
    let host = Host::persistent();
    host.run(&["block", "rename", "main", "Review"]);
    let mut observer = fixture::observe(&host.socket);
    let (before, tabs) = observer();
    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();

    let main = before.process("main").unwrap();
    let request = |terminal, label: Option<&str>| {
        ApiRequest::Block(BlockRequest::Rename {
            terminal,
            label: label.map(str::to_owned),
        })
    };
    let rejected = |command, reason: &str| {
        let error = fixture::workspace_request(&host.socket, &command).unwrap_err();
        assert!(error.contains(reason), "{error}");
        let (after, current) = fixture::observe(&host.socket)();
        assert_eq!(after.version.revision, before.version.revision);
        assert_eq!(after.terminals, before.terminals);
        assert_eq!(current, tabs);
        assert_eq!(saved_label(&db, "main").as_deref(), Some("Review"));
    };

    for invalid in ["", " padded ", "bad\nname", &"é".repeat(33)] {
        rejected(request(main, Some(invalid)), "Invalid pane label");
    }
    rejected(
        request(fixture::stale_process(), None),
        "original terminal closed",
    );

    db.execute_batch(
        "CREATE TRIGGER reject_rename BEFORE UPDATE ON workspaces
         BEGIN SELECT RAISE(ABORT, 'rename storage failure'); END;",
    )
    .unwrap();
    host.edit(&request(main, Some("Review")));
    rejected(request(main, Some("Build")), "rename storage failure");
    rejected(request(main, None), "rename storage failure");

    db.execute_batch("DROP TRIGGER reject_rename").unwrap();
    host.edit(&request(main, None));
    let (after, _) = observer();
    assert_eq!(after.version.revision, before.version.revision + 1);
    assert_eq!(label(&after, "main"), None);
    assert_eq!(saved_label(&db, "main"), None);
}

#[test]
fn losing_the_reply_keeps_one_durable_rename() {
    let host = Host::persistent();
    let mut observer = fixture::observe(&host.socket);
    let (before, _) = observer();
    let command = ApiRequest::Block(BlockRequest::Rename {
        terminal: host.process("main"),
        label: Some("Accepted".into()),
    });

    let mut connection = UnixStream::connect(&host.socket).unwrap();
    framing::write_command(&mut connection, &command).unwrap();
    drop(connection);

    let (after, _) = observer();
    assert_eq!(after.version.revision, before.version.revision + 1);
    assert_eq!(label(&after, "main"), Some("Accepted"));
    drop(observer);
    let host = host.restart();
    assert_eq!(
        label(&fixture::observe(&host.socket)().0, "main"),
        Some("Accepted")
    );
}
