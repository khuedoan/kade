use super::fixture::{self, Host};
use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowView;
use std::fs;

#[test]
fn host_opens_and_restores_64_sessions_and_64_tabs_in_one_session() {
    let host = Host::persistent();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    for index in 1..64 {
        host.run(&["session", "new", &format!("Group {index}")]);
    }
    rejects(&host, &["session", "new", "Extra"], "Session limit");

    let mut tabs = Vec::new();
    for _ in 0..64 {
        tabs.push(host.json::<WindowView>(&["window", "new", "--session", "Work"]));
    }
    rejects(
        &host,
        &["window", "new", "--session", "Work"],
        "Session tab limit",
    );
    let other: WindowView = host.json(&["window", "new", "--session", "Group 1"]);

    let (catalog, open) = fixture::observe(&host.socket)();
    assert_eq!(catalog.sessions.len(), 64);
    assert_eq!(catalog.terminals.len(), 66);
    assert_eq!(open.len(), 65);
    assert!(open.contains(&other));
    assert_eq!(
        open.iter()
            .filter(|tab| tab.session == Some(work.id))
            .count(),
        64
    );

    host.run(&["session", "close", "Work"]);
    let receipt: RestoreReceipt = host.json(&["session", "undo", "Work"]);
    assert_eq!(receipt.windows.len(), 64);
    assert_eq!(fixture::observe(&host.socket)().1, open);

    let host = host.restart();
    let (after, restored) = fixture::observe(&host.socket)();
    assert_ne!(after.version.epoch, catalog.version.epoch);
    assert_eq!(after.sessions, catalog.sessions);
    assert_eq!(restored, open);
    assert_eq!(after.terminals.len(), catalog.terminals.len());

    for tab in [&tabs[0], &tabs[63], &other] {
        let block = tab.layout.blocks[0];
        let before = catalog.terminal(block).unwrap();
        let terminal = after.terminal(block).unwrap();
        assert_ne!(terminal.process_id, before.process_id);
        host.run(&[
            "send",
            "--submit",
            &terminal.name,
            "printf 'capacity-%s' ready",
        ]);
        fixture::wait_for("output from a restored terminal", || {
            host.run(&["capture", &terminal.name])
                .contains("capacity-ready")
                .then_some(())
        });
    }
    host.stop();
}

#[test]
fn transfer_and_undo_use_the_destination_session_capacity() {
    let runtime = fixture::private_runtime();
    let config = runtime.path().join("config/kade");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.lua"),
        "return { workspace = { max_tabs_per_session = 1, max_terminals = 6 } }",
    )
    .unwrap();
    let host = Host::start(runtime);
    for session in ["Work", "Review", "Other"] {
        host.run(&["session", "new", session]);
    }
    let first: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let second: WindowView = host.json(&["window", "new", "--session", "Review"]);
    let first_id = first.id.to_string();
    let second_id = second.id.to_string();

    let before = fixture::observe(&host.socket)().1;
    rejects(
        &host,
        &["window", "session", "Other", &first_id, &second_id],
        "Session tab limit",
    );
    assert_eq!(fixture::observe(&host.socket)().1, before);

    host.run(&["window", "close", &first_id]);
    host.run(&["window", "session", "Work", &second_id]);
    rejects(&host, &["window", "undo", &first_id], "Session tab limit");
    host.run(&["window", "session", "Other", &second_id]);
    assert_eq!(host.undo(&["window", "undo", &first_id]), first);

    host.run(&["window", "close", &first_id]);
    let replacement: WindowView = host.json(&["window", "new", "--session", "Work"]);
    assert_ne!(replacement.id, first.id);
    rejects(&host, &["window", "undo", &first_id], "Session tab limit");

    fs::write(
        config.join("config.lua"),
        "return { workspace = { max_tabs_per_session = 0, max_terminals = 0, max_sessions = 0 } }",
    )
    .unwrap();
    let report: serde_json::Value = host.json(&["config", "check", "--json"]);
    for field in [
        "max_tabs",
        "max_tabs_per_session",
        "max_terminals",
        "max_sessions",
    ] {
        assert_eq!(report["settings"][field], 0, "{field}");
    }
    host.run(&["config", "reload"]);
    let restored = host.undo(&["window", "undo", &first_id]);
    assert_eq!(restored.layout, first.layout);
    assert_eq!(restored.id, first.id);
}

fn rejects(host: &Host, args: &[&str], diagnostic: &str) {
    let reply = host.command().args(args).output().unwrap();
    assert!(!reply.status.success(), "{args:?}: {reply:?}");
    let error = String::from_utf8(reply.stderr).unwrap();
    assert!(error.contains(diagnostic), "{args:?}: {error}");
}
