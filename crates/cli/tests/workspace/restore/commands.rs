use crate::fixture;
use kade_protocol::api::window::WindowView;
use rusqlite::Connection;
use std::fs;
use std::path::Path;

fn assert_restored_command_shell(socket: &Path, block: &str, project: &Path) {
    fixture::run(
        socket,
        &[
            "send",
            "--submit",
            block,
            "printf '%s\\n' \"$PWD\" \"${RECOVERY_FIXTURE-unset}\" > recovered",
        ],
    );
    let recovered = fixture::wait_for("the restored shell to accept input", || {
        let output = fs::read_to_string(project.join("recovered")).ok()?;
        output.ends_with("unset\n").then_some(output)
    });
    assert_eq!(recovered, format!("{}\nunset\n", project.display()));
    assert_eq!(
        fs::read_to_string(project.join("starts")).unwrap(),
        "private-env\n"
    );
    assert!(!project.join("replayed").exists());
}

#[test]
fn placed_commands_restore_as_shells_after_stop_or_crash() {
    for crash in [false, true] {
        let runtime = fixture::private_runtime();
        let root = runtime.path();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        let config = root.join("config/kade/config.lua");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            config,
            "return { workspace = { restore_scrollback = true } }",
        )
        .unwrap();
        let (mut host, socket) = fixture::spawn_host(root, true);
        let run = |args: &[&str]| fixture::run(&socket, args);
        let json = |args: &[&str]| fixture::json::<WindowView>(&socket, args);
        run(&["session", "new", "Work"]);
        let window = json(&[
            "window",
            "new",
            "--session",
            "Work",
            "--label",
            "build",
            "--cwd",
            project.to_str().unwrap(),
            "--env",
            "RECOVERY_FIXTURE=private-env",
            "--",
            "/bin/sh",
            "-ec",
            "printf '%s\\n' \"$RECOVERY_FIXTURE\" >> starts; echo private-output; exec cat",
            "test",
            "private-argument",
        ]);
        let build = window.layout.blocks[0].to_string();
        let split = json(&[
            "window",
            "split",
            &window.id.to_string(),
            &build,
            "right",
            "--percent",
            "35",
            "--label",
            "logs",
            "--",
            "cat",
        ]);
        let detached = run(&["run", "--label", "detached", "--", "cat"]);
        let (before, windows) = fixture::observe(&socket)();
        let detached = before.process(detached.trim()).unwrap().block;
        let private_input = "echo private-input > replayed";
        run(&["send", "--submit", &build, private_input]);
        fixture::wait_for(
            "the original command to display its output and input",
            || {
                let output = run(&["capture", &build]);
                (output.contains("private-output") && output.contains(private_input)).then_some(())
            },
        );
        assert_eq!(
            fs::read_to_string(project.join("starts")).unwrap(),
            "private-env\n"
        );

        if crash {
            host.crash();
        } else {
            host.stop();
        }
        let database = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
        let record: String = database
            .query_row("SELECT snapshot FROM workspaces", [], |row| row.get(0))
            .unwrap();
        for secret in [
            "private-argument",
            "private-env",
            "private-output",
            "private-input",
        ] {
            assert!(!record.contains(secret), "saved private marker {secret}");
        }

        let (_host, _) = fixture::spawn_host(root, true);
        let (after, restored) = fixture::observe(&socket)();
        assert_eq!(
            restored, windows,
            "placed command layout after crash={crash}"
        );
        assert!(after.terminal(detached).is_none());
        for (block, label) in split.layout.blocks.iter().zip(["build", "logs"]) {
            let prior = before.terminal(*block).unwrap();
            let current = after.terminal(*block).unwrap();
            assert_eq!(current.session, prior.session);
            assert_eq!(current.name, prior.name);
            assert_eq!(current.label.as_deref(), Some(label));
            assert_ne!(current.process_id, prior.process_id);
            assert!(!run(&["capture", &block.to_string()]).contains("private-"));
        }

        assert_restored_command_shell(&socket, &build, &project);
    }
}

#[test]
fn recovery_follows_command_exit_close_and_undo() {
    let runtime = fixture::private_runtime();
    let (mut host, socket) = fixture::spawn_host(runtime.path(), true);
    let run = |args: &[&str]| fixture::run(&socket, args);
    let window = |args: &[&str]| fixture::json::<WindowView>(&socket, args);
    let start = |label, options: &[&str]| {
        let mut args = vec!["window", "new", "--label", label];
        args.extend_from_slice(options);
        args.extend(["--", "/bin/sh", "-c", "read -r line; echo done"]);
        window(&args)
    };

    let exited = start("exited", &[]);
    let held = start("keep-open", &["--keep-open"]);
    let closed = start("closed", &[]);
    let undone = start("undone", &[]);
    let undone_process = || {
        fixture::observe(&socket)()
            .0
            .terminal(undone.layout.blocks[0])
            .unwrap()
            .process_id
    };
    let original = undone_process();

    run(&["window", "close", &closed.id.to_string()]);
    run(&["window", "close", &undone.id.to_string()]);
    run(&["window", "undo", &undone.id.to_string()]);
    assert_eq!(undone_process(), original);

    let held_block = held.layout.blocks[0].to_string();
    run(&["send", "--submit", &held_block, "finish"]);
    fixture::wait_for("completed command to display its keep-open screen", || {
        run(&["capture", &held_block, "--screen"])
            .contains("Press Enter to close")
            .then_some(())
    });
    let ended = exited.layout.blocks[0].to_string();
    run(&["send", "--submit", &ended, "finish"]);
    fixture::wait_for("exited command to leave the workspace", || {
        fixture::catalog_tab(&socket, exited.id)
            .is_none()
            .then_some(())
    });
    host.crash();

    let (_host, _) = fixture::spawn_host(runtime.path(), true);
    let (catalog, windows) = fixture::observe(&socket)();
    assert_eq!(
        windows.iter().map(|window| window.id).collect::<Vec<_>>(),
        [held.id, undone.id],
    );
    for tab in [&held, &undone] {
        assert_eq!(
            fixture::catalog_tab(&socket, tab.id).unwrap().layout,
            tab.layout
        );
    }
    assert_ne!(undone_process(), original);
    assert!(catalog.terminal(closed.layout.blocks[0]).is_none());
    assert!(catalog.terminal(exited.layout.blocks[0]).is_none());
    run(&["send", "--submit", &held_block, "echo ready > from-shell"]);
    fixture::wait_for("the keep-open pane to accept shell input", || {
        (fs::read_to_string(runtime.path().join("from-shell"))
            .ok()?
            .trim()
            == "ready")
            .then_some(())
    });
}

#[test]
fn command_placement_respects_failed_and_disabled_saves() {
    let runtime = fixture::private_runtime();
    let root = runtime.path();
    let (mut host, socket) = fixture::spawn_host(root, true);
    let run = |args: &[&str]| fixture::run(&socket, args);
    let window = |args: &[&str]| fixture::json::<WindowView>(&socket, args);
    let saved = window(&["window", "new", "--label", "saved", "--", "cat"]);
    let observe = || serde_json::to_value(fixture::observe(&socket)()).unwrap();
    let before = observe();
    let database = Connection::open(root.join("kade/resume.sqlite3")).unwrap();
    let record = || -> String {
        database
            .query_row("SELECT snapshot FROM workspaces", [], |row| row.get(0))
            .unwrap()
    };

    database
        .execute_batch(
            "CREATE TRIGGER fail_placement BEFORE UPDATE ON workspaces
             BEGIN SELECT RAISE(ABORT, 'command placement save failed'); END;",
        )
        .unwrap();
    let id = saved.id.to_string();
    let block = saved.layout.blocks[0].to_string();
    let split = ["window", "split", &id, &block, "right", "--", "cat"];
    for args in [&["window", "new", "--", "cat"][..], &split] {
        let output = fixture::cli(&socket).args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("command placement save failed"),
            "{output:?}"
        );
        assert_eq!(observe(), before);
    }
    database
        .execute_batch("DROP TRIGGER fail_placement")
        .unwrap();
    let expected = window(&split);
    host.stop();
    let persisted = record();

    let (mut temporary, _) = fixture::spawn_host(root, false);
    assert_eq!(run(&["window", "list"]), "");
    let unsaved = window(&["window", "new", "--label", "unsaved", "--", "cat"]);
    assert!(fixture::catalog_tab(&socket, unsaved.id).is_some());
    temporary.stop();
    assert_eq!(record(), persisted);

    let (_host, _) = fixture::spawn_host(root, true);
    assert_eq!(fixture::observe(&socket)().1, [expected]);
    assert!(fixture::catalog_tab(&socket, unsaved.id).is_none());
}
