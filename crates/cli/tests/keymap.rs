//! Inspect actions and shortcuts without a display or workspace server.

use anyhow::{Result, ensure};
use serde_json::Value;
use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Output};
use std::{fs, io};

fn run(path: &Path) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_kade"))
        .arg("keymap")
        .arg(path)
        .output()
}

#[test]
fn exported_shortcuts_work_as_lua_bindings() -> Result<()> {
    fn bindings(table: &Value) -> String {
        let mut text = String::new();
        for (key, action) in table.as_object().unwrap() {
            write!(text, "[{key:?}] = {action},").unwrap();
        }
        text
    }

    let root = tempfile::tempdir()?;
    let path = root.path().join("config.lua");
    fs::write(&path, "return {}")?;
    let output = run(&path)?;
    ensure!(output.status.success());
    let keys: Value = serde_json::from_slice(&output.stdout)?;
    #[cfg(target_os = "macos")]
    for chord in keys["bindings"].as_object().unwrap().keys() {
        if let Some(key) = chord.strip_prefix("alt+") {
            ensure!(
                key.chars().count() != 1 && !matches!(key, "left" | "right"),
                "Mac terminal input reserved by {chord}"
            );
        }
    }
    let global = bindings(&keys["bindings"]);
    let mut modes = String::new();
    for (name, mode) in keys["modes"].as_object().unwrap() {
        let options = &keys["mode_options"][name];
        write!(
            modes,
            "[{name:?}] = {{once = {}, exclusive = {}, bindings = {{{}}}}},",
            options["once"],
            options["exclusive"],
            bindings(mode)
        )?;
    }
    fs::write(
        &path,
        format!("return {{shortcuts = {{bindings = {{{global}}}, modes = {{{modes}}}}}}}"),
    )?;
    let check = run(&path)?;
    ensure!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert_eq!(serde_json::from_slice::<Value>(&check.stdout)?, keys);
    #[cfg(target_os = "macos")]
    ensure!(keys["bindings"]["cmd+shift+n"] == "app.new_window");
    Ok(())
}

#[test]
fn list_command_ids_without_evaluating_the_configuration() -> Result<()> {
    let home = tempfile::tempdir()?;
    fs::create_dir(home.path().join("kade"))?;
    fs::write(
        home.path().join("kade/config.lua"),
        "error('invalid config')",
    )?;
    let output = Command::new(env!("CARGO_BIN_EXE_kade"))
        .env("XDG_CONFIG_HOME", home.path())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .arg("actions")
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let catalog: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(catalog["app.new_window"]["label"] == "New window");
    ensure!(catalog["app.new_window"]["client"] == false);
    ensure!(catalog["window.new"]["label"] == "New tab");
    ensure!(catalog["window.new"]["client"] == true);
    ensure!(catalog["host.add"]["label"] == "Add a machine");
    ensure!(catalog["host.add"]["client"] == false);
    ensure!(catalog.get("New tab").is_none());
    ensure!(catalog["pane.split right"]["id"] == "pane.split");
    ensure!(catalog["pane.split up"]["id"] == "pane.split");
    ensure!(catalog["pane.focus up"]["client"] == true);
    ensure!(catalog["block.close"]["client"] == false);

    let book = include_str!("../../../docs/reference/actions.md");
    let (_, rows) = book.split_once("| --- | --- | --- |\n").unwrap();
    let mut expected = String::new();
    for (invocation, entry) in catalog.as_object().unwrap() {
        let label = entry["label"].as_str().unwrap();
        let client = if entry["client"] == true { "Yes" } else { "No" };
        writeln!(expected, "| `{invocation}` | {label} | {client} |")?;
    }
    assert_eq!(rows, expected);
    Ok(())
}

#[test]
fn reflect_user_shortcuts_and_mode_options() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");
    fs::write(
        &path,
        r#"return {
        shortcuts = {
            bindings = {["alt+p"]=false, ["alt+x"]="mode.enter split",
                        ["alt+2"]=false, ["alt+left"]="window.new",
                        ["ctrl+="]=false, ["cmd+="]=false},
            show_hints = false,
            modes = {split = {bindings = {s="pane.split right", x=false}, once=true, exclusive=false}, empty={}},
        },
        actions = { ["Never run"] = function() error("must not run") end },
    }"#,
    )?;
    let keys: Value = serde_json::from_slice(&run(&path)?.stdout)?;
    ensure!(keys["bindings"].get("alt+p") == Some(&Value::Null));
    ensure!(keys["bindings"]["alt+x"] == "mode.enter split");
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "alt"
    };
    ensure!(keys["bindings"][format!("{primary}+t")] == "window.new");

    ensure!(keys["bindings"]["alt+enter"] == "pane.split best");
    #[cfg(target_os = "macos")]
    ensure!(keys["bindings"]["cmd+enter"] == "pane.split best");
    ensure!(keys["bindings"].get("enter").is_none());

    ensure!(keys["bindings"]["alt+left"] == "window.new");
    let right = if cfg!(target_os = "macos") {
        "cmd+alt+right"
    } else {
        "alt+right"
    };
    ensure!(keys["bindings"][right] == "pane.focus right");
    ensure!(keys["bindings"][format!("{primary}+9")] == "window.select 9");
    ensure!(keys["bindings"].get("alt+2") == Some(&Value::Null));
    ensure!(keys["bindings"]["ctrl+shift+f"] == "terminal.find");
    ensure!(keys["bindings"]["cmd+f"] == "terminal.find");

    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    ensure!(keys["bindings"].get(format!("{modifier}+=")) == Some(&Value::Null));
    ensure!(keys["bindings"][format!("{modifier}+shift+=")] == "font.increase");

    for (key, action) in [("c", "terminal.copy"), ("v", "terminal.paste")] {
        for modifier in ["ctrl+shift", "cmd"] {
            ensure!(keys["bindings"][format!("{modifier}+{key}")] == action);
        }
    }

    ensure!(keys["show_hints"] == false);
    ensure!(keys["modes"]["empty"] == serde_json::json!({}));
    ensure!(keys["mode_options"]["empty"]["exclusive"] == true);
    ensure!(keys["mode_options"]["split"]["exclusive"] == false);
    ensure!(keys["mode_options"]["split"]["once"] == true);
    ensure!(keys["modes"]["split"].get("x") == Some(&Value::Null));
    ensure!(keys["modes"]["split"]["s"] == "pane.split right");

    Ok(())
}

#[test]
fn invalid_keymap_produces_no_partial_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");
    for invalid in [
        "return {shortcuts={bindings={x='No such action'}}}",
        "return {workspace={sidebar_width=99}}",
    ] {
        fs::write(&path, invalid)?;
        let output = run(&path)?;
        ensure!(!output.status.success() && output.stdout.is_empty());
    }
    Ok(())
}

#[test]
fn invalid_or_private_actions_stop_before_connecting() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (args, expected) in [
        (
            &["client", "do", "pane.split", "east"][..],
            "invalid arguments",
        ),
        (&["client", "do", "terminal.paste"], "requires local input"),
        (
            &["lua", "-e", r#"kade.ui.action("block.close")"#],
            "requires local input",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kade"))
            .env("KADE_SOCKET", dir.path().join("absent"))
            .args(args)
            .output()?;
        let message = String::from_utf8_lossy(&output.stderr);
        ensure!(
            !output.status.success() && message.contains(expected),
            "{args:?}: {message}"
        );
    }
    Ok(())
}
