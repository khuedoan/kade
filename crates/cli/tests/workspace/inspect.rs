use crate::fixture::{self, Host};
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::session::{SessionCreateReceipt, SessionView};
use kade_protocol::api::window::WindowView;
use serde_json::Value;

#[test]
fn whoami_reports_the_invoking_block_even_while_detached() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Project"]);
    let window: WindowView = host.json(&["window", "new", "--session", "Project"]);
    let block: TerminalBinding = host.json(&["block", "new", "Project"]);
    let id = block.process.block.to_string();
    let context = |args: &[&str]| -> Value {
        let output = host
            .command()
            .env("KADE_BLOCK", &id)
            .env("KADE_TERMINAL", "main")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let outside: Value = host.json(&["whoami", "--json"]);
    assert!(
        outside["block"].is_null() && outside["window"].is_null() && outside["session"].is_null()
    );
    let detached = context(&["whoami", "--json"]);
    assert_eq!(
        detached["process"],
        serde_json::to_value(block.process).unwrap()
    );
    assert_eq!(detached["block"], id);
    assert!(detached["window"].is_null());
    assert_eq!(detached["session"], session.id.to_string());
    assert_eq!(detached["epoch"], outside["epoch"]);

    host.run(&["block", "place", &id, "1", "right"]);
    let placed = context(&["whoami", "--json"]);
    assert_eq!(placed["window"], window.id.to_string());
    assert_eq!(placed["process"], detached["process"]);
    assert_eq!(
        context(&["window", "inspect", "--json"])["id"],
        window.id.to_string()
    );
    let details = context(&["session", "inspect", "--json"]);
    assert_eq!(details["active_window"], window.id.to_string());
    assert_eq!(details["blocks"].as_array().unwrap().len(), 2);
    let script = format!(
        r#"
        local me = kade.whoami()
        assert(me.window == "{}")
        assert(me.block == "{id}")
        assert(me.process.block == me.block)
        assert(kade.session(me.session):snapshot().active_window == me.window)
        assert(kade.window(me.window):snapshot().session == me.session)
        print(me.protocol)
    "#,
        window.id
    );
    assert_eq!(context(&["lua", "-e", &script]), placed["protocol"]);
}

#[test]
fn inspection_scopes_positions_and_default_focus_to_the_requested_session() {
    let host = Host::new();
    for name in ["Front", "Back"] {
        host.run(&["session", "new", name]);
        host.run(&["window", "new", "--session", name]);
    }
    for resource in ["session", "window"] {
        assert!(
            !host
                .command()
                .args([resource, "inspect"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let back: Value = host.json(&["window", "inspect", "1", "--session", "Back", "--json"]);
    let active: Value = host.json(&["window", "inspect", "--session", "back", "--json"]);
    assert_eq!(back["id"], active["id"]);
    let front: Value = host.json(&["window", "inspect", "1", "--json"]);
    assert_ne!(front["id"], back["id"]);
    assert!(
        !host
            .command()
            .args([
                "window",
                "inspect",
                front["id"].as_str().unwrap(),
                "--session",
                "Back"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn shell_environment_contains_the_persistent_block_id() {
    let host = Host::new();
    let expected = fixture::observe(&host.socket)()
        .0
        .process("main")
        .unwrap()
        .block;
    host.run(&[
        "send",
        "--submit",
        "main",
        "printf '\\nblock=%s\\n' \"$KADE_BLOCK\"",
    ]);
    let line = format!("block={expected}");
    fixture::wait_for("shell block ID", || {
        host.run(&["capture", "main"])
            .lines()
            .any(|s| s == line)
            .then_some(())
    });
}

#[test]
fn a_pending_save_keeps_the_last_committed_sessions_available() {
    use kade_client::api;
    use kade_protocol::api::request::{ApiRequest, SessionRequest};
    use kade_protocol::api::session::SessionInfo;
    use kade_protocol::terminal::AttachMode;
    use rusqlite::{Connection, ErrorCode};
    use std::thread;
    use std::time::Duration;

    let runtime = fixture::private_runtime();
    let undo_period = 1;
    super::undo::set_undo_period(runtime.path(), undo_period);
    let host = Host::with_storage(runtime, true);
    let expiring: WindowView = host.json(&["window", "new"]);
    let pid = super::tabs::pid(&host.socket, &host.name(expiring.layout.blocks[0]));
    let front: SessionCreateReceipt = host.json(&["session", "new", "Front"]);
    let back: SessionCreateReceipt = host.json(&["session", "new", "Back"]);
    let window: WindowView = host.json(&["window", "new", "--session", "Back"]);
    let path = host.path("kade/resume.sqlite3");
    host.run(&["window", "close", &expiring.id.to_string()]);
    let reader = Connection::open(&path).unwrap();
    let probe = Connection::open(path).unwrap();
    probe.busy_timeout(Duration::ZERO).unwrap();
    reader
        .execute_batch("BEGIN; SELECT snapshot FROM workspaces")
        .unwrap();
    let rename = fixture::send(
        &host.socket,
        &ApiRequest::Session(SessionRequest::Rename {
            id: front.id,
            name: "Renamed".to_owned(),
        }),
    );

    fixture::wait_for("a writer waiting to commit the rename", || {
        let error = probe.execute_batch("BEGIN IMMEDIATE; ROLLBACK").err()?;
        (error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)).then_some(())
    });

    let inspect = |id| -> SessionInfo {
        let request = ApiRequest::Session(SessionRequest::Inspect { id });
        let mut stream = fixture::send(&host.socket, &request);
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        match api::read_reply(&mut stream, &request)
            .expect("read the last durable layout during a save")
        {
            api::Reply::Record(_, data) => serde_json::from_slice(&data).unwrap(),
            reply => panic!("expected a session, got {reply:?}"),
        }
    };
    let other = inspect(back.id);
    assert_eq!(other.name, "Back");
    assert_eq!(other.windows, [window.id]);
    assert_eq!(other.blocks, window.layout.blocks);
    assert_eq!(inspect(front.id).name, "Front");
    thread::sleep(Duration::from_secs(undo_period.into()));
    super::update::check_during_save(host.root()).expect("manage the host while a save is pending");
    assert_eq!(inspect(back.id), other);

    let mut observe = fixture::observe(&host.socket);
    let (catalog, windows) = observe();
    assert_eq!(
        catalog.sessions,
        [front.clone().into_session(), back.clone().into_session()]
    );
    assert!(windows.contains(&window));
    let terminal = catalog
        .terminals
        .iter()
        .find(|pane| pane.block_id == window.layout.blocks[0])
        .unwrap();
    let name = terminal.name.as_str();
    let _viewer = host.attach(AttachMode::Watch, name);
    host.run(&["send", "--submit", name, "printf '\nworker=%s\n' ready"]);
    fixture::wait_for("input on a different session", || {
        host.run(&["capture", name])
            .lines()
            .any(|line| line == "worker=ready")
            .then_some(())
    });

    reader.execute_batch("COMMIT").unwrap();
    let reply = fixture::read_records::<SessionView>(rename).unwrap();
    assert_eq!(reply[0].name, "Renamed");
    let (updated, _) = observe();
    assert_eq!(updated.sessions[0], reply[0]);
    fixture::wait_for("expired process after the save", || {
        (!fixture::alive(&pid)).then_some(())
    });
    assert_eq!(inspect(front.id).name, "Renamed");
    assert_eq!(inspect(back.id), other);
}
