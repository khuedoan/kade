use crate::fixture::{self, HOST, Host, Process};
use crate::support;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, COMMAND, PROBE};
use kade_protocol::api::session::{SessionCreateReceipt, SessionView};
use kade_protocol::api::window::WindowView;
use kade_protocol::frame;
use serde_json::Value;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

fn cli(socket: &Path, args: &[&str]) -> Output {
    fixture::cli(socket).args(args).output().unwrap()
}

fn wait_then(socket: &Path, args: &[&str], close: impl FnOnce()) {
    let relay = fixture::private_runtime();
    let path = relay.path().join("wait.sock");
    let listener = support::listen(&path);
    let mut child = Process(
        Command::new(HOST)
            .env("KADE_SOCKET", &path)
            .args(args)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let forward = |from: &mut UnixStream, to: &mut UnixStream| {
        let (op, bytes) = frame::read_frame(from).unwrap();
        frame::write_frame(to, op, &bytes).unwrap();
        op
    };

    let start = || {
        let mut client = support::accept(&listener);
        let mut host = UnixStream::connect(socket).unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(forward(&mut client, &mut host), PROBE);
        assert_eq!(forward(&mut host, &mut client), PROBE);
        assert_eq!(forward(&mut client, &mut host), COMMAND);
        (host, client)
    };
    if args.contains(&"--session") || args.contains(&"--window") {
        let mut client = support::accept(&listener);
        let mut host = UnixStream::connect(socket).unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(forward(&mut client, &mut host), CATALOG_SUBSCRIBE);
        assert_eq!(forward(&mut host, &mut client), b'm');
    }
    let (mut host, mut client) = start();
    assert_eq!(forward(&mut host, &mut client), b'h');

    close();

    loop {
        match forward(&mut host, &mut client) {
            b'h' => (),
            b'x' => break,
            other => panic!("unexpected wait response {other}"),
        }
    }

    assert!(child.wait("successful wait").success());
}

#[test]
fn waiting_for_a_tab_observes_close_even_if_undone_and_last_pane_exit() {
    let host = Host::new();
    let tab = host.json::<Value>(&["window", "new"]);
    let id = tab["id"].as_str().unwrap();
    let pane = tab["layout"]["blocks"][0].as_str().unwrap();

    wait_then(
        &host.socket,
        &["wait", "--window", id, "--timeout", "5s"],
        || {
            host.run(&["window", "close", id]);
            host.run(&["window", "undo", id]);
        },
    );

    wait_then(&host.socket, &["wait", "--window", id], || {
        host.run(&["send", "--submit", pane, "exit 7"]);
    });

    let unknown = cli(&host.socket, &["wait", "--window", id, "--timeout", "0"]);
    assert_eq!(unknown.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&unknown.stderr),
        format!("Error: window target {id:?} not found\n")
    );
}

#[test]
fn session_wait_tracks_the_id_across_rename_name_reuse_undo_and_deletion() {
    let host = Host::new();
    let session = host.json::<Value>(&["session", "new", "Build"]);
    let id = session["id"].as_str().unwrap();

    wait_then(&host.socket, &["wait", "--session", "build"], || {
        host.run(&["session", "rename", id, "Archive"]);
        host.run(&["session", "new", "Build"]);
        host.run(&["session", "close", id]);
        host.run(&["session", "undo", id]);
    });

    let command = serde_json::json!({
        "op": "server.wait", "target": {"kind": "session", "id": id}, "timeout_ms": 5_000,
    })
    .to_string();
    wait_then(&host.socket, &["api", "request", &command], || {
        host.run(&["session", "delete", id]);
    });

    assert_eq!(host.json::<Value>(&["session", "list"])["name"], "Build");
}

#[test]
fn timed_wait_leaves_the_target_open_and_preserves_pane_status() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let tab = host.json::<Value>(&["window", "new", "--session", "Work"]);
    let id = tab["id"].as_str().unwrap();

    for args in [
        &["wait", "main", "--timeout", "25ms"][..],
        &["wait", "--window", id, "--timeout=0"],
        &["wait", "--timeout", "0s", "--session", "Work"],
    ] {
        let output = cli(&host.socket, args);
        assert_eq!(output.status.code(), Some(124), "{args:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("Wait timed out"));
    }

    assert_eq!(
        host.json::<SessionView>(&["session", "list"]),
        session.into_session()
    );
    assert_eq!(host.json::<Value>(&["window", "list"]), tab);

    let job = host.run(&["run", "--", "/bin/sh", "-c", "exit 17"]);

    for args in [
        &["wait", job.trim(), "--timeout", "1m"][..],
        &["wait", job.trim(), "--timeout", "0"],
        &["wait", job.trim()],
    ] {
        assert_eq!(cli(&host.socket, args).status.code(), Some(17));
    }

    for value in ["-1", "1.5s", "forever", "18446744073709551615h"] {
        let invalid = cli(&host.socket, &["wait", "main", "--timeout", value]);
        assert!(!invalid.status.success());
        assert_ne!(invalid.status.code(), Some(124));
    }
}

#[test]
fn capture_stops_before_the_cursor_in_text_vt_html_and_the_json_api() {
    let host = Host::new();
    let script = r"printf 'early-marker\n'; seq 1 140
printf '\033[31mwide-界\033[0mAFTER\nBELOW\033[1A\r\033[7C'; read -r input";
    let job = host.run(&["run", "--", "/bin/sh", "-c", script]);
    let name = job.trim();
    fixture::wait_for("live screen below the cursor", || {
        host.run(&["capture", name, "--screen"])
            .contains("BELOW")
            .then_some(())
    });

    let history = host.run(&["capture", name, "--to-cursor"]);
    assert!(history.contains("early-marker"));
    assert!(history.ends_with("wide-界"), "{history:?}");

    for format in ["text", "vt", "html"] {
        let capture = host.run(&[
            "capture",
            name,
            "--to-cursor",
            "--screen",
            "--format",
            format,
        ]);

        assert!(capture.contains("wide-"), "{format}: {capture:?}");
        assert!(!capture.contains("early-marker"));
        assert!(!capture.contains("AFTER"));
        assert!(!capture.contains("BELOW"));
    }

    let request = serde_json::json!({"op":"terminal.capture", "terminal":host.process(name), "range":{"to_cursor":{"screen_only":false}}}).to_string();
    let response = host.json::<Value>(&["api", "request", &request]);
    let bytes: Vec<u8> = serde_json::from_value(response["output"].clone()).unwrap();
    assert_eq!(bytes, history.as_bytes());
    assert!(host.run(&["capture", name]).contains("AFTER"));

    host.run(&["send", "--submit", name, "done"]);
    host.run(&["wait", name]);
    fixture::wait_for("finished capture restriction", || {
        let output = cli(&host.socket, &["capture", name, "--to-cursor"]);
        String::from_utf8_lossy(&output.stderr)
            .contains("Finished jobs")
            .then_some(())
    });
}

#[test]
fn capture_handles_the_origin_and_a_pending_wrap_at_the_right_margin() {
    let host = Host::new();
    let script = r#"printf 'hidden\033[H'; read -r input
set -- $(stty size); printf '\033[2J\033[H%*s' "$2" X; read -r input"#;
    let job = host.run(&["run", "--", "/bin/sh", "-c", script]);
    let name = job.trim();

    fixture::wait_for("text at the cursor", || {
        host.run(&["capture", name])
            .contains("hidden")
            .then_some(())
    });
    assert_eq!(host.run(&["capture", name, "--to-cursor"]), "");

    host.run(&["send", "--submit", name, ""]);
    fixture::wait_for("last column", || {
        host.run(&["capture", name, "--screen"])
            .contains('X')
            .then_some(())
    });
    assert!(
        host.run(&["capture", name, "--screen", "--to-cursor"])
            .ends_with('X')
    );
}

#[test]
fn a_failed_command_stays_visible_until_enter_but_wait_and_capture_already_work() {
    let host = Host::new();
    let start = |script: &str| {
        let tab: WindowView = host.json(&["window", "new", "--", "/bin/sh", "-c", script]);
        tab.layout.blocks[0].to_string()
    };
    let visible = |id: &str| {
        fixture::observe(&host.socket)()
            .0
            .terminals
            .iter()
            .any(|entry| entry.name == id || entry.block_id.to_string() == id)
    };
    let wait = |id: &str| {
        cli(&host.socket, &["wait", id, "--timeout", "3s"])
            .status
            .code()
    };

    let error = start("printf 'build failed' >&2; exit 17");
    assert_eq!(wait(&error), Some(17));
    assert!(visible(&error));
    assert_eq!(host.run(&["capture", &error]), "build failed");

    let screen = host.run(&["capture", &error, "--screen"]);
    assert!(screen.contains("build failed"), "{screen}");
    assert!(
        screen.contains("status 17. Press Enter to close."),
        "{screen}"
    );

    assert!(!cli(&host.socket, &["send", &error, "x"]).status.success());
    assert!(
        !cli(&host.socket, &["send-key", &error, "ctrl+enter"])
            .status
            .success()
    );
    let release = cli(
        &host.socket,
        &["send-key", &error, "enter", "--action", "release"],
    );
    assert!(
        !release.status.success(),
        "releasing Enter must leave the error visible"
    );
    assert!(visible(&error));

    host.run(&["send", &error, "\r"]);
    fixture::wait_for("dismissal", || (!visible(&error)).then_some(()));
    assert_eq!(wait(&error), Some(17));
    assert_eq!(host.run(&["capture", &error]), "build failed");

    for action in ["press", "repeat"] {
        let held = start("exit 19");
        assert_eq!(wait(&held), Some(19));
        assert!(visible(&held));

        host.run(&["send-key", &held, "enter", "--action", action]);
        fixture::wait_for("dismissal on Enter", || (!visible(&held)).then_some(()));
    }

    let success = start("exit 0");
    let delayed = start("sleep 0.4; exit 9");
    let detached = host.run(&["run", "--", "/bin/sh", "-c", "exit 8"]);

    for (id, code) in [(success.as_str(), 0), (&delayed, 9), (detached.trim(), 8)] {
        assert_eq!(wait(id), Some(code));
        fixture::wait_for("automatic dismissal", || (!visible(id)).then_some(()));
    }
}

#[test]
fn wait_and_capture_accept_literal_pane_names_that_match_options() {
    let host = Host::new();
    let tab = host.json::<Value>(&["window", "new"]);

    for name in ["--help", "-h", "--window", "--session", "--timeout", "--"] {
        let launch = serde_json::json!({
            "op": "window.launch", "request_id": uuid::Uuid::new_v4().simple().to_string(),
            "target": {"kind": "split", "id": tab["id"], "pane": name,
                "anchor": host.process(&host.name(serde_json::from_value(tab["layout"]["blocks"][0].clone()).unwrap())), "direction": "right", "percent": 50},
            "argv": ["/bin/sh", "-c", "printf literal; exit 23"],
        });
        host.run(&["api", "request", &launch.to_string()]);

        for args in [
            &["wait", "--", name][..],
            &["wait", "--timeout=0", "--", name],
            &["wait", "--timeout", "0", "--", name],
        ] {
            assert_eq!(cli(&host.socket, args).status.code(), Some(23), "{args:?}");
        }

        assert_eq!(host.run(&["capture", "--", name]), "literal");
    }
}

#[test]
fn wait_and_capture_help_work_without_a_workspace() {
    for (name, expected) in [("wait", "--timeout"), ("capture", "--to-cursor")] {
        let output = Command::new(HOST)
            .args([name, "--help"])
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("KADE_SOCKET")
            .output()
            .unwrap();

        assert!(output.status.success());
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(help.contains(expected));
        assert!(help.contains(&format!("Usage: kade {name} ")), "{help}");
    }
}
