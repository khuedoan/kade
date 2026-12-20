//! Validate files locally and reload only the running host's own file.

use crate::fixture::{self, Host};
use crate::undo::set_undo_period;
use anyhow::Result;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, WORKSPACE_CATALOG};
use kade_protocol::api::window::{SplitPolicy, WindowView};
use kade_protocol::frame;
use serde_json::{Value, json};
use std::fs;
use std::process::Output;

fn failure(output: &Output, expected: &str) {
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(expected),
        "{expected:?} missing from {error}"
    );
}

#[test]
fn check_uses_local_defaults_or_an_explicit_file_without_a_host() -> Result<()> {
    let runtime = fixture::private_runtime();
    let socket = runtime.path().join("tty.sock");
    let check = || {
        let mut cli = fixture::cli(&socket);
        cli.env("KADE_SERVER", "elsewhere")
            .args(["config", "check", "--json"]);
        cli
    };

    let defaults = check().output()?;
    assert!(defaults.status.success(), "{defaults:?}");
    let report: Value = serde_json::from_slice(&defaults.stdout)?;
    assert_eq!(report["exists"], false);
    assert_eq!(report["settings"]["undo_seconds"], 60);

    let file = runtime.path().join("candidate.lua");
    failure(&check().arg(&file).output()?, "candidate.lua");
    fs::write(
        &file,
        r#"return {
        workspace = { max_sessions = 2 },
        terminal = { startup_command = { "sh", "-c", "private argument" } },
        actions = { Sample = function() error("do not run") end },
    }"#,
    )?;
    let output = check().arg(&file).output()?;
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["path"], file.to_str().unwrap());
    assert_eq!(report["exists"], true);
    assert_eq!(report["settings"]["max_sessions"], 2);
    assert!(!report.to_string().contains("private argument"));

    fs::write(
        &file,
        r#"return {shortcuts = {bindings = {["ctrl+x"] = "unknown"}}}"#,
    )?;
    let invalid = check().arg(&file).output()?;
    failure(&invalid, "unknown");
    let report: Value = serde_json::from_slice(&invalid.stdout)?;
    assert!(
        report["diagnostics"][0]
            .as_str()
            .unwrap()
            .contains("unknown")
    );
    failure(
        &fixture::cli(&socket).args(["config", "reload"]).output()?,
        "running",
    );
    assert!(!socket.exists());
    Ok(())
}

#[test]
fn reload_uses_only_the_selected_local_hosts_own_file() -> Result<()> {
    let host = Host::new();
    set_undo_period(host.root(), 15);
    let before = host.version();
    let reload = ["config", "reload", "--json"];
    for args in [
        ["--server", "studio", "config", "check"],
        ["--server", "studio", "config", "reload"],
        ["--server", "unix:///unrelated", "config", "reload"],
    ] {
        failure(
            &host.command().args(args).output()?,
            "requires the local workspace",
        );
    }
    failure(
        &host
            .command()
            .env("KADE_SERVER", "studio")
            .args(reload)
            .output()?,
        "requires the local workspace",
    );
    failure(
        &host
            .command()
            .env("KADE_SOCKET", host.path("other.sock"))
            .args(reload)
            .output()?,
        "workspace socket",
    );
    let extra = host.command().args(reload).arg("some.lua").output()?;
    failure(&extra, "some.lua");
    assert_eq!(host.version(), before);

    let output = host
        .command()
        .env("KADE_SERVER", "studio")
        .env("XDG_CONFIG_HOME", host.path("elsewhere"))
        .args(["--server", "local"])
        .args(reload)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["generation"], 2);
    assert_eq!(fixture::observe(&host.socket)().0.undo_seconds, 15);
    Ok(())
}

#[test]
fn private_settings_apply_without_publishing_the_file_or_a_new_revision() -> Result<()> {
    let host = Host::new();
    host.run(&["session", "new", "Allowed"]);
    let before = host.version();
    let config = host.path("config/kade/config.lua");
    fs::create_dir_all(config.parent().unwrap())?;
    let source = r#"return {
        terminal = { startup_command = { "/bin/sh", "-c", "echo private-marker" } },
        workspace = { max_sessions = 1 },
        actions = { Secret = function() error("private-marker") end },
    }"#;
    fs::write(&config, source)?;
    let report: Value = host.json(&["config", "reload", "--json"]);
    assert_eq!(report, json!({"generation": 2, "outcome": "applied"}));
    failure(
        &host.command().args(["session", "new", "Denied"]).output()?,
        "Session limit",
    );
    assert_eq!(host.version(), before);
    let mut stream = host.open(CATALOG_SUBSCRIBE, WORKSPACE_CATALOG);
    let (tag, snapshot) = frame::read_frame(&mut stream)?;
    assert_eq!(tag, b'm');
    assert!(!String::from_utf8(snapshot)?.contains("private-marker"));

    fs::write(
        &config,
        source.replace("max_sessions = 1", "max_sessions = 1, undo_seconds = 15"),
    )?;
    host.run(&["config", "reload"]);
    let (tag, change) = frame::read_frame(&mut stream)?;
    assert_eq!(tag, b'd');
    assert_eq!(
        serde_json::from_slice::<Value>(&change)?,
        json!({
            "base": before, "revision": before.revision + 1, "focus": null, "undo_seconds": 15,
        })
    );
    Ok(())
}

#[test]
fn new_shells_use_new_defaults_and_prior_closes_keep_their_deadlines() -> Result<()> {
    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new"]);
    let name = host.name(tab.layout.blocks[0]);
    let original = host.process(&name);
    host.run(&["window", "close", &tab.id.to_string()]);

    let directory = host.path("new location");
    fs::create_dir(&directory)?;
    let config = host.path("config/kade/config.lua");
    fs::create_dir_all(config.parent().unwrap())?;
    fs::write(
        &config,
        format!(
            r#"return {{
        terminal = {{
            initial_directory = "{}",
            startup_command = {{ "/bin/sh", "-c", "pwd > started && exec /bin/sh" }},
        }},
        workspace = {{ undo_seconds = 0 }},
    }}"#,
            directory.display()
        ),
    )?;
    host.run(&["config", "reload"]);
    assert_eq!(host.undo(&["window", "undo", &tab.id.to_string()]), tab);
    assert_eq!(host.process(&name), original);
    let added: WindowView = host.json(&["window", "new"]);
    fixture::wait_for("new shell command and directory", || {
        (fs::read_to_string(directory.join("started")).ok()?.trim() == directory.to_str().unwrap())
            .then_some(())
    });
    host.run(&["window", "close", &added.id.to_string()]);
    let undo = host
        .command()
        .args(["window", "undo", &added.id.to_string()])
        .output()?;
    assert!(!undo.status.success(), "{undo:?}");
    Ok(())
}

#[test]
fn reload_publishes_one_revision_and_keeps_the_last_valid_settings() -> Result<()> {
    let host = Host::persistent();
    let config = host.path("config/kade/config.lua");
    fs::create_dir_all(config.parent().unwrap())?;
    host.run(&["session", "new", "Work"]);
    let tab: WindowView = host.json(&["window", "new", "--session", "Work"]);
    let original = host.process("main");
    let mut watch = fixture::observe(&host.socket);
    let (before, windows) = watch();

    fs::write(
        &config,
        "return {workspace = {undo_seconds = 7, auto_balance_splits = false, max_sessions = 1, max_tabs = 1, max_terminals = 1}}",
    )?;
    let report: Value = host.json(&["config", "check", "--json"]);
    assert_eq!(report["settings"]["undo_seconds"], 7);
    assert_eq!(host.version(), before.version);

    let result: Value = host.json(&["config", "reload", "--json"]);
    assert_eq!(result["generation"], 2);
    let (after, current) = watch();
    assert_eq!(after.version.epoch, before.version.epoch);
    assert_eq!(after.version.revision, before.version.revision + 1);
    assert_eq!(after.undo_seconds, 7);
    assert_eq!(after.split_policy, SplitPolicy::AnchorOnly);
    assert_eq!(current, windows);
    assert_eq!(after.sessions, before.sessions);
    assert_eq!(host.process("main"), original);

    let again: Value = host.json(&["config", "reload", "--json"]);
    assert_eq!(again["generation"], 3);
    assert_eq!(host.version(), after.version);
    let bad_shortcut = br#"return {
        workspace = { undo_seconds = 0 },
        shortcuts = { bindings = { ["alt+t"] = "unknown" } },
    }"#;
    for (generation, source) in [
        (4, bad_shortcut.as_slice()),
        (5, b"return {"),
        (6, b"\xff"),
        (7, br#"error("private failure")"#),
    ] {
        fs::write(&config, source)?;
        let invalid = host
            .command()
            .args(["config", "reload", "--json"])
            .output()?;
        failure(&invalid, "config check");
        assert_eq!(
            serde_json::from_slice::<Value>(&invalid.stdout)?,
            json!({"generation": generation, "outcome": "invalid"})
        );
        assert_eq!(host.version(), after.version);
    }
    for (args, limit) in [
        (&["session", "new", "Extra"][..], "Session limit"),
        (&["window", "new"], "tab limit"),
        (&["run", "--", "/bin/true"], "terminal limit"),
    ] {
        failure(&host.command().args(args).output()?, limit);
    }
    host.run(&["send", "--submit", "main", "printf alive > response"]);
    fixture::wait_for("existing shell", || {
        (fs::read(host.path("response")).ok()? == b"alive").then_some(())
    });
    assert_eq!(host.process("main"), original);
    host.run(&["session", "close", "Work"]);
    assert_eq!(host.undo(&["session", "undo", "Work"]), tab);

    fs::remove_file(config)?;
    host.run(&["config", "reload"]);
    assert_eq!(fixture::observe(&host.socket)().0.undo_seconds, 60);
    host.run(&["session", "new", "Extra"]);
    let host = host.restart();
    assert_eq!(host.json::<WindowView>(&["window", "list"]), tab);
    Ok(())
}
