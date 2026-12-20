use crate::fixture::{self, Host};
use kade_client::api::{close_id, request_id};
use kade_protocol::api::block::{LaunchOptions, TerminalBinding, TerminalResource};
use kade_protocol::api::catalog::RestoreReceipt;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, ClientRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{CloseTarget, UndoSelector};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, SplitAxis, SplitSide, TiledLayout,
    WindowLayout, WindowView,
};
use kade_protocol::{Rejection, RequestId, WindowId, frame};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn restoring_a_tab_title_preserves_its_shells() {
    let host = Host::new();
    let id: WindowId = "a".repeat(32).parse().unwrap();
    let create = fixture::new_tab(id);
    let before = host.tab(&create);
    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id,
        name: Some("Pinned".into()),
    }));
    let reset = ApiRequest::Window(WindowRequest::Rename { id, name: None });
    host.edit(&reset);
    let after = host.tab(&create);
    assert!(after.layout.automatic_name);
    assert_ne!(after.layout.name, "Pinned");
    assert_eq!(after.layout.blocks, before.layout.blocks);
    host.edit(&reset);
    assert_eq!(host.tab(&create).layout.name, after.layout.name);
}

#[test]
fn closed_tab_keeps_its_identity_until_undo() {
    let host = Host::new();
    let id: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let created = host.tab(&fixture::new_tab(id));
    host.edit(&fixture::close_tab(&host.socket, id));

    let adoption = ApiRequest::Window(WindowRequest::Create {
        id,
        layout: WindowLayout {
            name: "An unrelated tab".into(),
            automatic_name: false,
            blocks: vec![host.process("main")],
            tree: TiledLayout::Pane { pane: 0 },
            floating: Vec::new(),
        },
        before: None,
    });
    host.reject(&adoption);

    assert_eq!(
        host.tab(&fixture::resolve_undo(&host, None, UndoSelector::Window(id)).unwrap()),
        created,
        "Undo restored a different tab"
    );
}

#[test]
fn undo_pane_reopens_a_tab_emptied_by_a_move() {
    let host = Host::new();
    let source: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let destination: WindowId = "0123456789abcdef0123456789abcde0".parse().unwrap();
    let close = close_id();

    let first = host.tab(&fixture::new_tab(source)).layout.blocks[0];
    let second = "other-shell".to_owned();
    host.tab(&fixture::split(
        source,
        &second,
        host.process(&host.name(first)),
        SplitAxis::Horizontal,
    ));

    host.tab(&fixture::new_tab(destination));

    host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
        at: host.version(),
        client: None,
        source,
        terminals: vec![host.process(&host.name(first))],
        close,
    }));

    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id: source,
        name: Some("Moved work".into()),
    }));
    host.edit(&ApiRequest::Window(WindowRequest::Rename {
        id: destination,
        name: Some("Tab 2".into()),
    }));

    host.tab(&ApiRequest::Block(BlockRequest::Move {
        focus: MoveFocus::Follow,
        request_id: request_id(),
        pane: host.process(&second),
        from: MoveSource::Window(source),
        to: MoveDestination::Split(MoveSplit {
            id: destination,
            anchor: None,
            axis: SplitAxis::Horizontal,
            side: SplitSide::After,
            ratio: None,
        }),
    }));

    let restored = host.tab(&ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Blocks(close),
    }));
    assert_eq!(restored.id, source);
    assert_eq!(restored.layout.blocks, [first]);
    assert_ne!(restored.layout.name, "Tab 2");

    let destination = fixture::catalog_tab(&host.socket, destination).unwrap();
    assert!(
        destination
            .layout
            .blocks
            .contains(&host.blocks([&second])[0])
    );
}

#[test]
fn cli_tab_workflow_keeps_the_same_layout_after_undo() {
    let host = Host::new();
    let command = |args: &[&str]| host.run(args);
    let created: WindowView = serde_json::from_str(&command(&["window", "new"])).unwrap();
    let id = &created.id.to_string();
    let first = &created.layout.blocks[0].to_string();

    let split: WindowView =
        serde_json::from_str(&command(&["window", "split", id, first, "down"])).unwrap();
    assert_eq!(split.layout.blocks.len(), 2);
    assert_eq!(split.layout.blocks[0], created.layout.blocks[0]);
    assert!(matches!(
        split.layout.tree,
        TiledLayout::Split {
            axis: SplitAxis::Vertical,
            ..
        }
    ));

    command(&["window", "rename", id, "Test run"]);
    let listed: WindowView = serde_json::from_str(&command(&["window", "list"])).unwrap();
    assert_eq!(listed.id, created.id);
    assert_eq!(listed.layout.name, "Test run");

    command(&["window", "close", id]);
    assert_eq!(command(&["window", "list"]), "");

    let reply: RestoreReceipt = serde_json::from_str(&command(&["window", "undo", id])).unwrap();
    let [restored] = reply.windows.try_into().unwrap();
    assert_eq!(restored.id, created.id);
    assert_eq!(restored.layout.blocks, split.layout.blocks);
    assert_eq!(restored.layout.tree, split.layout.tree);
}

#[test]
fn hosted_tabs_and_splits_inherit_the_live_shell_directory() {
    let runtime = fixture::private_runtime();
    fs::create_dir(runtime.path().join("split directory")).unwrap();
    let host = Host::start(runtime);
    let created: WindowView = host.json(&["window", "new"]);
    let anchor = &host.name(created.layout.blocks[0]);
    let expected = host.path("split directory");

    let report_dir = |pane: &str, command: &str| {
        host.run(&["send", "--submit", pane, command]);
        fixture::wait_for("shell working directory", || {
            host.run(&["capture", pane])
                .lines()
                .find_map(|line| line.strip_prefix("kade-cwd=").map(str::to_owned))
        })
    };

    let cd = format!(
        "cd '{}' && printf '\\nkade-cwd=%s\\n' \"$PWD\"",
        expected.display()
    );
    assert_eq!(report_dir(anchor, &cd), expected.to_str().unwrap());

    let split: WindowView =
        host.json(&["window", "split", &created.id.to_string(), anchor, "right"]);
    assert_eq!(
        report_dir(
            &split.layout.blocks[1].to_string(),
            "printf '\\nkade-cwd=%s\\n' \"$PWD\""
        ),
        expected.to_str().unwrap()
    );

    let source = created.focus.focused_block_id.to_string();
    let main = fixture::observe(&host.socket)()
        .0
        .process("main")
        .unwrap()
        .block
        .to_string();
    let open = |block: &str, args: &[&str]| {
        let output = host
            .command()
            .env("KADE_BLOCK", block)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let tab: WindowView = serde_json::from_slice(&output.stdout).unwrap();
        report_dir(
            &tab.layout.blocks[0].to_string(),
            "printf '\\nkade-cwd=%s\\n' \"$PWD\"",
        )
    };
    assert_eq!(
        open(&source, &["window", "new"]),
        expected.to_str().unwrap()
    );
    assert_eq!(open(&source, &["window", "new", "--cwd", "/"]), "/");
    host.run(&["session", "new", "Other"]);
    assert_eq!(
        open(&source, &["window", "new", "--session", "Other"]),
        host.root().to_str().unwrap()
    );

    assert_eq!(report_dir("main", &cd), expected.to_str().unwrap());
    assert_eq!(open(&main, &["window", "new"]), expected.to_str().unwrap());
    assert_eq!(
        open(&main, &["window", "new", "--session", "Other"]),
        host.root().to_str().unwrap()
    );

    host.run(&["window", "session", "Other", &created.id.to_string()]);
    assert_eq!(
        open(&source, &["window", "new"]),
        expected.to_str().unwrap()
    );
    host.run(&["window", "session", "--none", &created.id.to_string()]);
    host.run(&["window", "close", &created.id.to_string()]);
    let stale = host
        .command()
        .env("KADE_BLOCK", &source)
        .args(["window", "new"])
        .output()
        .unwrap();
    assert_eq!(stale.status.code(), Some(3));
    assert_eq!(
        String::from_utf8_lossy(&stale.stderr),
        format!("Error: block target {source:?} not found\n")
    );
}

#[test]
fn cli_opens_tabs_and_splits_with_launch_options() {
    let host = Host::new();
    let directory = host.path("working directory");
    fs::create_dir(&directory).unwrap();
    let cwd = directory.to_str().unwrap();

    let created: WindowView = host.json(&["window", "new", "--cwd", cwd]);
    let anchor = &host.name(created.layout.blocks[0]);
    host.run(&["send", "--submit", anchor, "pwd"]);
    fixture::wait_for("shell working directory", || {
        host.run(&["capture", anchor])
            .lines()
            .any(|line| line == cwd)
            .then_some(())
    });

    let result = directory.join("result");
    let updated: WindowView = host.json(&[
        "window",
        "split",
        &created.id.to_string(),
        anchor,
        "down",
        "--",
        "sh",
        "-c",
        "printf '%s\\n' \"$#\" \"$1\" \"$2\" > result",
        "kade-test",
        "with spaces",
        "",
    ]);

    assert_eq!(updated.layout.blocks.len(), 2);
    host.run(&["wait", &updated.layout.blocks[1].to_string()]);
    assert_eq!(fs::read_to_string(result).unwrap(), "2\nwith spaces\n\n");

    fixture::wait_for("completed command pane to close", || {
        let tab: WindowView = host.json(&["window", "list"]);
        (tab.layout.blocks == created.layout.blocks).then_some(())
    });
}

#[test]
fn cli_rejects_conflicting_targets_and_failed_launches_without_changing_tabs() {
    let host = Host::new();
    let original: WindowView = host.json(&["window", "new", "--label", "Editor"]);
    let id = &original.id.to_string();
    let pane = &host.name(original.layout.blocks[0]);

    let reject = |args: &[&str], reason: &str| {
        let output = host.command().args(args).output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}");
        assert!(error.contains(reason), "{args:?}: {error}");
        assert_eq!(
            host.json::<WindowView>(&["window", "list"]),
            original,
            "{args:?}"
        );
    };

    reject(
        &["window", "new", "--session", "a", "--session", "b"],
        "--session",
    );
    reject(&["window", "split", "up", "--split", "left"], "--split");
    reject(
        &["window", "split", id, pane, "--block", pane],
        "Split anchor specified twice",
    );
    reject(
        &["window", "split", id, pane, "--no-session"],
        "--no-session",
    );
    reject(&["window", "new", "--block", pane], "--block");
    reject(&["run", "--percent=50", "pwd"], "--split");
    reject(&["run", "--group-with", pane, "pwd"], "--split");
    reject(&["run", "--block", pane, "pwd"], "--split");

    reject(
        &["run", "--cwd", "/dev/null", "--wait", "--", "pwd"],
        "Cannot use working directory /dev/null",
    );
    reject(
        &["window", "new", "--cwd", "/dev/null"],
        "Cannot use working directory /dev/null",
    );

    let missing = host.path("missing-program");
    reject(
        &["window", "new", "--", missing.to_str().unwrap()],
        "missing-program",
    );
}

#[test]
fn a_cli_split_selects_the_new_block_unless_the_caller_keeps_focus() {
    let host = Host::new();
    let first: WindowView = host.json(&["window", "new"]);
    let id = first.id.to_string();
    let anchor = first.focus.focused_block_id.to_string();
    let split: WindowView = host.json(&["window", "split", &id, &anchor]);
    let selected = split.layout.blocks[1];
    assert_eq!(split.focus.focused_block_id, selected);
    let background: WindowView = host.json(&["window", "split", &id, &anchor, "--focus=false"]);
    assert_eq!(background.focus, split.focus);
    let raw = host.tab(&fixture::split(
        first.id,
        "api",
        host.process(&host.name(first.focus.focused_block_id)),
        SplitAxis::Horizontal,
    ));
    assert_eq!(raw.focus, split.focus);
}

#[test]
fn directed_splits_size_the_new_pane_and_publish_labels_and_focus() {
    let host = Host::new();
    let created: WindowView = host.json(&["window", "new", "--label", "Editor", "--focus"]);
    let anchor = &host.name(created.layout.blocks[0]);
    let catalog =
        || serde_json::from_str::<serde_json::Value>(&host.run(&["api", "catalog"])).unwrap();
    let original = catalog();
    assert_eq!(
        original["focus"]["block_id"],
        created.focus.focused_block_id.to_string()
    );
    assert_eq!(original["terminals"][1]["label"], "Editor");

    for (dir, axis, new_side, percent) in [
        ("left", "x", "a", 30),
        ("right", "x", "b", 70),
        ("up", "y", "a", 30),
        ("down", "y", "b", 70),
        ("best-fit", "x", "b", 70),
    ] {
        let tab: WindowView = host.json(&[
            "window",
            "split",
            &created.id.to_string(),
            anchor,
            dir,
            "--percent",
            "30",
            "--focus=false",
        ]);

        let mut node = serde_json::to_value(tab.layout.tree).unwrap();
        while node["a"]["k"] == "s" || node["b"]["k"] == "s" {
            let side = if node["a"]["k"] == "s" { "a" } else { "b" };
            node = node[side].take();
        }

        assert_eq!(node["d"], axis);
        assert_eq!(node["r"], f64::from(percent) / 100.);
        assert_eq!(node[new_side]["i"], tab.layout.blocks.len() - 1);
    }

    host.run(&["block", "rename", anchor, "Review"]);
    assert_eq!(catalog()["terminals"][1]["label"], "Review");
    host.run(&["block", "rename", anchor, ""]);
    assert!(catalog()["terminals"][1].get("label").is_none());
    assert_eq!(catalog()["focus"], original["focus"]);

    for args in [
        &[
            "window",
            "split",
            &created.id.to_string(),
            anchor,
            "left",
            "--percent",
            "0",
        ][..],
        &["window", "new", "--env", "KADE_TERMINAL=oops"],
        &["window", "new", "--env", "KADE_BLOCK=oops"],
        &["window", "new", "--label", "\n"],
        &["window", "new", "--keep-open"],
    ] {
        assert!(!host.command().args(args).output().unwrap().status.success());
    }

    assert_eq!(catalog()["terminals"].as_array().unwrap().len(), 7);
}

#[test]
fn kept_job_finishes_before_dismissal_and_env_is_local() {
    let host = Host::new();
    let output = host
        .command()
        .env("KADE_TEST_COPY", "copied")
        .args([
            "run",
            "--wait",
            "--keep-open",
            "--env",
            "KADE_TEST_COPY",
            "--env",
            "KADE_TEST_JOB=a = b",
            "--env",
            "COLORTERM=custom",
            "--label",
            "Build",
            "--",
            "sh",
            "-c",
            r#"printf '%s %s %s' "$KADE_TEST_JOB" "$KADE_TEST_COPY" "$COLORTERM"; exit 7"#,
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let name = str::from_utf8(&output.stdout).unwrap().trim();
    assert!(host.run(&["terminals"]).contains(name));
    assert!(host.run(&["capture", name]).contains("a = b copied custom"));

    host.run(&["send", name, "\r"]);
    fixture::wait_for("kept job to close", || {
        (!host.run(&["terminals"]).contains(name)).then_some(())
    });
    assert!(host.run(&["capture", name]).contains("a = b copied custom"));

    host.run(&[
        "run",
        "--wait",
        "--",
        "sh",
        "-c",
        r#"test -z "$KADE_TEST_JOB$KADE_TEST_COPY" &&
           test "$TERM/$COLORTERM/$TERM_PROGRAM" = xterm-256color/truecolor/Kade"#,
    ]);
}

#[test]
fn a_program_and_a_window_keep_separate_receipts_for_the_same_request_id() {
    let host = Host::new();
    let window = fixture::new_tab("0123456789abcdef0123456789abcdef".parse().unwrap());
    let ApiRequest::Window(WindowRequest::Launch { request_id, .. }) = &window else {
        unreachable!()
    };
    let run = |focus| {
        ApiRequest::Terminal(TerminalRequest::Run {
            request_id: *request_id,
            session: None,
            argv: None,
            cwd: None,
            wait: false,
            options: LaunchOptions {
                focus: Some(focus),
                ..LaunchOptions::default()
            },
        })
    };
    let send = |request: &ApiRequest| {
        frame::read_frame(&mut fixture::send(&host.socket, request)).unwrap()
    };
    let placement = host.tab(&window);
    let (tag, data) = send(&run(false));
    assert_eq!(tag, b'm', "{}", String::from_utf8_lossy(&data));
    let program: TerminalBinding = serde_json::from_slice(&data).unwrap();
    assert!(!placement.layout.blocks.contains(&program.process.block));
    let version = fixture::observe(&host.socket)().0.version;

    assert_eq!(send(&run(true)).0, b'e');
    assert_eq!(send(&run(false)), (tag, data));
    assert_eq!(host.tab(&window), placement);
    assert_eq!(fixture::observe(&host.socket)().0.version, version);
}

#[test]
fn failed_shell_saves_release_the_process_and_reserve_no_receipt() {
    let host = Host::persistent();
    let tab = host.tab(&fixture::new_tab(
        "0123456789abcdef0123456789abcdef".parse().unwrap(),
    ));
    let db = Connection::open(host.root().join("kade/resume.sqlite3")).unwrap();
    let mut create = fixture::new_tab("0123456789abcdef0123456789abcdee".parse().unwrap());
    let mut split = fixture::split(
        tab.id,
        "new-pane",
        host.process(&host.name(tab.layout.blocks[0])),
        SplitAxis::Horizontal,
    );
    for command in [&mut create, &mut split] {
        let ApiRequest::Window(WindowRequest::Launch { options, .. }) = command else {
            unreachable!()
        };
        options.focus = Some(true);
    }
    let detached = ApiRequest::Terminal(TerminalRequest::Run {
        request_id: RequestId::new([5; 16]).unwrap(),
        session: None,
        argv: None,
        cwd: None,
        wait: false,
        options: LaunchOptions {
            focus: Some(true),
            ..LaunchOptions::default()
        },
    });

    let observe = || serde_json::to_value(fixture::observe(&host.socket)()).unwrap();
    let before = observe();
    let terminals = host.run(&["terminals"]);
    db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE UPDATE ON workspaces
         BEGIN SELECT RAISE(ABORT, 'launch storage failure'); END;",
    )
    .unwrap();
    for command in [&create, &split, &detached] {
        let (tag, error) = frame::read_frame(&mut fixture::send(&host.socket, command)).unwrap();
        assert_eq!(tag, b'e');
        assert!(
            Rejection::decode(&error)
                .unwrap()
                .to_string()
                .contains("launch storage failure")
        );
        assert_eq!(observe(), before);
        assert_eq!(host.run(&["terminals"]), terminals);
    }

    db.execute_batch("DROP TRIGGER fail_save").unwrap();
    for command in [&create, &split, &detached] {
        let send = || frame::read_frame(&mut fixture::send(&host.socket, command)).unwrap();
        let revision = fixture::observe(&host.socket)().0.version.revision;
        let reply = send();
        assert!(matches!(reply.0, b't' | b'm'));
        assert_eq!(send(), reply);
        assert_eq!(
            fixture::observe(&host.socket)().0.version.revision,
            revision + 1
        );
    }
    let expected = fixture::observe(&host.socket)();
    drop(db);
    let host = host.restart();
    let (catalog, tabs) = fixture::observe(&host.socket)();
    assert_eq!(tabs, expected.1);
    let ids = |panes: &[TerminalResource]| panes.iter().map(|p| p.block_id).collect::<Vec<_>>();
    assert_eq!(ids(&catalog.terminals), ids(&expected.0.terminals));
}

#[test]
fn a_failed_save_kills_a_shell_that_ignores_hangup() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let shell = root.join("stubborn");
    fixture::write_executable(
        &shell,
        "#!/bin/sh\ntrap '' HUP\necho $$ >> \"$HOME/pids\"\nwhile [ -e \"$HOME/pids\" ]; do sleep 1; done\n",
    );
    let mut host = fixture::spawn_host_at(root, &socket, &shell, true);
    let pids = || fs::read_to_string(root.join("pids")).unwrap_or_default();
    fixture::wait_for("the first shell", || {
        (pids().lines().count() == 1).then_some(())
    });

    let db = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    db.execute_batch(
        // Count long enough for the shell to install its trap.
        "CREATE TRIGGER fail_save BEFORE UPDATE ON workspaces BEGIN
             SELECT count(*) FROM (WITH RECURSIVE n(i) AS
                 (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000000) SELECT i FROM n);
             SELECT RAISE(ABORT, 'launch storage failure');
         END;",
    )
    .unwrap();
    let tab = fixture::new_tab("0123456789abcdef0123456789abcdee".parse().unwrap());
    fixture::workspace_request(&socket, &tab).unwrap_err();

    let pids = pids();
    let pid = pids.lines().nth(1).expect("the launch reached the shell");
    fixture::wait_for("the failed launch to stop", || {
        (!fixture::alive(pid)).then_some(())
    });
    host.crash();
}

#[test]
fn an_exited_shell_disappears_even_when_the_checkpoint_fails() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let log = root.join("checkpoint.log");
    let mut host = fixture::ready_host(
        fixture::host_command(root, Path::new("/bin/sh"), true)
            .env("RUST_LOG", "warn")
            .stderr(fs::File::create(&log).unwrap()),
        &socket,
    );
    let create = fixture::new_tab("0123456789abcdef0123456789abcdef".parse().unwrap());
    let tab = fixture::workspace_request(&socket, &create)
        .unwrap()
        .unwrap();
    let before = fixture::observe(&socket)().0;
    let name = &before.terminal(tab.layout.blocks[0]).unwrap().name;
    let database = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    database
        .execute_batch(
            "CREATE TRIGGER fail_exit_checkpoint BEFORE UPDATE ON workspaces
             BEGIN SELECT RAISE(ABORT, 'private checkpoint detail'); END;",
        )
        .unwrap();

    fixture::run(&socket, &["send", "--submit", name, "exit"]);
    fixture::wait_for("exited shell removed from catalog", || {
        let (catalog, windows) = fixture::observe(&socket)();
        (!windows.iter().any(|window| window.id == tab.id)).then(|| {
            assert!(catalog.process(name).is_none());
            assert_eq!(catalog.version.revision, before.version.revision + 1);
        })
    });
    let log = fs::read_to_string(log).unwrap();
    let diagnostic = log
        .lines()
        .find(|line| line.contains("Cannot checkpoint workspace"))
        .expect("a failed checkpoint has a diagnostic");
    assert!(diagnostic.contains("ConstraintViolation"), "{diagnostic}");
    assert!(
        !diagnostic.contains("private checkpoint detail"),
        "{diagnostic}"
    );
    assert!(!diagnostic.contains(root.to_str().unwrap()), "{diagnostic}");

    database
        .execute_batch("DROP TRIGGER fail_exit_checkpoint")
        .unwrap();
    host.stop();
    let (_host, socket) = fixture::spawn_host(root, true);
    let (catalog, windows) = fixture::observe(&socket)();
    assert!(catalog.process(name).is_none());
    assert!(!windows.iter().any(|window| window.id == tab.id));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_tabs_start_login_shells_unless_a_command_is_configured() {
    for (config, expected) in [
        ("return {}", "/bin/zsh .zshenv .zprofile .zshrc .zlogin"),
        (
            r#"return { terminal = { startup_command = { "/bin/zsh" } } }"#,
            "/bin/sh .zshenv .zshrc",
        ),
    ] {
        let runtime = fixture::private_runtime();
        let root = runtime.path();
        fs::create_dir_all(root.join("config/kade")).unwrap();
        fs::write(root.join("config/kade/config.lua"), config).unwrap();
        for file in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
            fs::write(root.join(file), format!("kade_files+=' {file}'\n")).unwrap();
        }

        let socket = root.join("tty.sock");
        let _host = fixture::spawn_host_at(root, &socket, Path::new("/bin/zsh"), false);
        let run = |args: &[&str]| fixture::run(&socket, args);
        run(&[
            "window",
            "new",
            "--label",
            "probe",
            "--env",
            "SHELL=/bin/sh",
        ]);

        let report = r#"printf '%s\n' "$SHELL$kade_files" > "$HOME/seen""#;
        run(&["send", "--submit", "probe", report]);
        let files = fixture::wait_for("the new tab to report its startup files", || {
            fs::read_to_string(root.join("seen"))
                .ok()
                .filter(|s| s.ends_with('\n'))
        });
        assert_eq!(files.trim_end(), expected, "{config}");
    }
}

fn login_tools(root: &Path) -> PathBuf {
    let shell = root.join("zsh");
    fixture::write_executable(
        &shell,
        "#!/bin/sh\nif [ \"$1\" = -l ]; then . \"$HOME/.zprofile\"; shift; fi\nexec /bin/sh \"$@\"\n",
    );
    for name in ["private tools", "replacement tools", "working directory"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    for (directory, tool) in [
        ("private tools", "kade-profile-tool"),
        ("replacement tools", "kade-reloaded-tool"),
    ] {
        fixture::write_executable(
            &root.join(directory).join(tool),
            r#"#!/bin/sh
printf '%s\000' "$PWD" "$KADE_SOCKET" "$TERM_PROGRAM" "${KADE_PROFILE_PRIVATE-unset}" "$@" > "$HOME/result"
"#,
        );
    }

    write_profile(root, "private tools");
    fs::write(root.join(".zlogout"), "printf 'profile logout\\n'\n").unwrap();
    if Path::new("/bin/zsh").exists() {
        PathBuf::from("/bin/zsh")
    } else {
        shell
    }
}

fn write_profile(root: &Path, directory: &str) {
    fs::write(
        root.join(".zprofile"),
        format!(
            "case $- in *i*) return ;; esac\n\
                 printf 'profile output\\n'; printf x >> \"$HOME/profile-runs\"\n\
                 export KADE_PROFILE_PRIVATE=secret KADE_SOCKET=wrong TERM_PROGRAM=wrong\n\
                 export PATH=\"$HOME/{directory}:$PATH\"\n"
        ),
    )
    .unwrap();
}

fn check_login_command(root: &Path, socket: &Path, prefix: &[&str], tool: &str) {
    let cwd = root.join("working directory");
    let pwd = cwd.to_str().unwrap();
    let literal = [
        "",
        "two words",
        "$(touch injected); >",
        "quote'\"\nand newline",
    ];
    let mut args = prefix.to_vec();
    args.extend(["--cwd", pwd, "--wait", "--", tool]);
    args.extend(literal);
    fixture::run(socket, &args);
    let mut expected = vec![pwd, socket.to_str().unwrap(), "Kade", "unset"];
    expected.extend(literal);
    expected.push("");
    assert_eq!(
        fs::read(root.join("result")).unwrap(),
        expected.join("\0").as_bytes()
    );
    assert!(!cwd.join("injected").exists());
}

fn reject_login_command(socket: &Path, args: &[&str], expected: &str) {
    let output = fixture::cli(socket).args(args).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(expected), "{error}");
    assert!(!error.contains("private tools"), "{error}");
}

#[test]
fn login_path_launches_workspace_programs_with_literal_arguments() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let shell = login_tools(root);
    let _host = fixture::spawn_host_with_path(
        root,
        &socket,
        &shell,
        false,
        Some(&fixture::search_path(&[])),
    );
    let check = |prefix: &[&str], tool: &str| check_login_command(root, &socket, prefix, tool);
    let reject = |args: &[&str], expected: &str| reject_login_command(&socket, args, expected);

    check(&["run"], "kade-profile-tool");
    check(&["window", "new"], "kade-profile-tool");
    let anchor: WindowView = fixture::json(&socket, &["window", "new"]);
    let id = anchor.id.to_string();
    let block = anchor.layout.blocks[0].to_string();
    check(&["window", "split", &id, &block], "kade-profile-tool");
    fixture::run(
        &socket,
        &[
            "lua",
            "-e",
            r#"assert(kade.run {argv = {"kade-profile-tool"}}:wait(5000) == 0)"#,
        ],
    );
    assert_eq!(fs::read(root.join("profile-runs")).unwrap(), b"x");

    reject(
        &["window", "new", "--", "missing-profile-tool"],
        "Unable to spawn",
    );
    reject(&["run", "--", "./kade-profile-tool"], "does not exist");
    reject(
        &[
            "run",
            "--env",
            "PATH=/usr/bin:/bin",
            "--",
            "kade-profile-tool",
        ],
        "Unable to spawn",
    );
    reject(
        &[
            "run",
            "--env",
            "KADE_SOCKET=wrong",
            "--",
            "kade-profile-tool",
        ],
        "KADE_SOCKET",
    );
    assert_eq!(fs::read(root.join("profile-runs")).unwrap(), b"x");

    fixture::run(&socket, &["run", "--wait", "--", "true"]);
    write_profile(root, "replacement tools");
    reject(&["run", "--", "kade-reloaded-tool"], "Unable to spawn");
    let config = root.join("config/kade/config.lua");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "return {").unwrap();
    let reply = fixture::cli(&socket)
        .args(["config", "reload", "--json"])
        .output()
        .unwrap();
    assert!(!reply.status.success());
    reject(&["run", "--", "kade-reloaded-tool"], "Unable to spawn");
    assert_eq!(fs::read(root.join("profile-runs")).unwrap(), b"x");
    fs::remove_file(&config).unwrap();
    let reply: serde_json::Value = fixture::json(&socket, &["config", "reload", "--json"]);
    assert_eq!(reply["outcome"], "applied");
    check(&["run"], "kade-reloaded-tool");
    reject(&["run", "--", "kade-profile-tool"], "Unable to spawn");
    assert_eq!(fs::read(root.join("profile-runs")).unwrap(), b"xx");

    fs::write(
        config,
        r#"return { terminal = { startup_command = { "kade-reloaded-tool", "startup" } } }"#,
    )
    .unwrap();
    fixture::run(&socket, &["config", "reload"]);
    fixture::run(&socket, &["window", "new", "--wait"]);
    assert!(
        fs::read(root.join("result"))
            .unwrap()
            .ends_with(b"startup\0")
    );
    assert_eq!(fs::read(root.join("profile-runs")).unwrap(), b"xxx");
}

#[test]
fn a_stalled_login_profile_leaves_the_workspace_writer_available() {
    use std::process::Stdio;

    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let socket = root.join("tty.sock");
    let shell = root.join("zsh");
    fixture::write_executable(
        &shell,
        r#"#!/bin/sh
if [ "$1" = -l ]; then
    printf '%s\n' "$$" >> "$HOME/sampling"
    exec sleep 20
fi
exec /bin/sh "$@"
"#,
    );
    let _host = fixture::spawn_host_at(root, &socket, &shell, false);
    let window: WindowView = fixture::json(&socket, &["window", "new"]);
    let id = window.id.to_string();
    let mut first = fixture::cli(&socket)
        .args(["run", "--wait", "--", "true"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let process = fixture::wait_for("login profile", || {
        fs::read_to_string(root.join("sampling"))
            .ok()
            .filter(|text| text.ends_with('\n'))
    });
    fixture::run(&socket, &["window", "rename", &id, "During profile"]);
    assert!(first.try_wait().unwrap().is_none());
    let status = fixture::wait_for("fallback after profile timeout", || {
        first.try_wait().unwrap()
    });
    assert!(status.success());
    assert!(!fixture::alive(process.trim()));
    fixture::run(&socket, &["run", "--wait", "--", "true"]);
    assert_eq!(fs::read_to_string(root.join("sampling")).unwrap(), process);
}
