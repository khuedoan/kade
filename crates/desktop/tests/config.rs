//! Inspect and validate configuration from the CLI without a window.

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};
use std::{fs, io};

fn run(path: &Path, op: &str) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_kade-desktop"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .args(["config", op])
        .arg(path)
        .output()
}

#[test]
fn inspect_configuration_without_opening_a_window() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");
    fs::write(
        &path,
        r#"return {
        terminal = {font_size = 9 + 7, padding_y = 0},
        workspace = {sidebar_width = 310, copy_on_select = true, client_control = {PrivateHost = "PrivateClient"}, max_sessions=1, max_tabs=2, max_terminals=3},
        actions = { ["Never run"] = function() error("must not run") end },
    }"#,
    )?;

    let check = run(&path, "check")?;
    ensure!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let show: Value = serde_json::from_slice(&run(&path, "show")?.stdout)?;
    ensure!(show["terminal"]["font_size"] == 16.0);
    ensure!(show["terminal"]["padding_y"] == 0.0);
    ensure!(show["terminal"]["startup_command"] == json!([]));

    ensure!(show["workspace"]["sidebar_width"] == 310);
    ensure!(show["workspace"]["copy_on_select"] == true);
    ensure!(show["workspace"]["focus_follows_mouse"] == false);

    let workspace = &show["workspace"];
    ensure!(workspace["client_control_count"] == 1);
    ensure!(!show.to_string().contains("Private"));

    ensure!(
        workspace["max_sessions"] == 1
            && workspace["max_tabs"] == 2
            && workspace["max_terminals"] == 3
    );
    ensure!(workspace["tab_indicators"] == true && workspace["tab_icons"] == true);
    ensure!(workspace["macos_activity_badge"] == false);
    ensure!(
        workspace["badge_states"]
            == json!({"blocked": true, "error": true, "working": false, "done": false})
    );
    ensure!(workspace["sidebar_swipe"] == true && workspace["restore_scrollback"] == false);
    ensure!(show["commands"][0] == "Never run");

    fs::write(
        &path,
        r#"return {terminal = {startup_command = {"sh", "-c", "echo hi", ""}}}"#,
    )?;
    let show: Value = serde_json::from_slice(&run(&path, "show")?.stdout)?;
    ensure!(show["terminal"]["startup_command"] == json!(["sh", "-c", "echo hi", ""]));

    Ok(())
}

#[test]
fn config_rejects_invalid_settings_without_partial_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");
    ensure!(
        !run(&path, "check")?.status.success(),
        "missing explicit file accepted"
    );

    for invalid in [
        r#"shortcuts = {bindings = {["alt+p"]="No such action"}}"#,
        r#"shortcuts = {bindings = {x = "New tab"}}"#,
        r#"shortcuts = {bindings = {x = "Connect to host"}}"#,
        "workspace = {inactive_background_opacity = 1.01}",
        "workspace = {inactive_content_opacity = 0/0}",
        "workspace = {sidebar_width = 99}",
        "terminal = {padding_y = -1}",
        "terminal = {startup_command = {[2]='bash'}}",
        "terminal = {font_size = 10.5}",
        "workspace = {max_tabs = 1025}",
        "workspace = {max_sessions = true}",
        "workspace = {max_tabs_per_session = 1025}",
        "workspace = {max_terminals = -1}",
        "workspace = {activity_indicators = {notification=true}}",
        "workspace = {badge_states = {notification=true}}",
        "workspace = {macos_activity_badge = 1}",
        "workspace = {sidebar_swipe = 1}",
        "workspace = {client_control={locality='invalid client'}}",
    ] {
        fs::write(&path, format!("return {{{invalid}}}"))?;

        for op in ["check", "show"] {
            let result = run(&path, op)?;
            ensure!(
                !result.status.success() && result.stdout.is_empty(),
                "{invalid}"
            );
            ensure!(String::from_utf8_lossy(&result.stderr).contains("Invalid config.lua"));
        }
    }

    Ok(())
}

#[test]
fn cursor_effect_settings_use_typed_choices() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");

    for (fields, effect, motion) in [
        ("", "off", "animated"),
        ("cursor_effect = 'comet'", "comet", "animated"),
        (
            "cursor_effect = 'rainbow', cursor_effect_motion = 'static'",
            "rainbow",
            "static",
        ),
    ] {
        fs::write(&path, format!("return {{terminal = {{{fields}}}}}"))?;
        let check = run(&path, "check")?;
        ensure!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
        let shown: Value = serde_json::from_slice(&run(&path, "show")?.stdout)?;
        ensure!(
            shown["terminal"]["cursor_effect"] == effect,
            "expected cursor_effect = '{effect}' for {fields:?}"
        );
        ensure!(
            shown["terminal"]["cursor_effect_motion"] == motion,
            "expected cursor_effect_motion = '{motion}' for {fields:?}"
        );
    }

    for fields in ["cursor_effect = true", "cursor_effect_motion = 'fast'"] {
        fs::write(&path, format!("return {{terminal = {{{fields}}}}}"))?;
        let result = run(&path, "check")?;
        ensure!(
            !result.status.success() && result.stdout.is_empty(),
            "{fields}"
        );
    }

    Ok(())
}

#[test]
fn inspect_pane_settings_for_both_sidebar_states() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");

    for (input, open, closed) in [
        ("", true, true),
        ("compact = true", false, true),
        ("pane_headers = false", false, false),
        (
            "pane_headers = false, pane_headers_when_sidebar_hidden = true",
            false,
            true,
        ),
        (
            "pane_headers = true, pane_headers_when_sidebar_hidden = false",
            true,
            false,
        ),
    ] {
        fs::write(&path, format!("return {{ workspace = {{ {input} }} }}"))?;

        let show = run(&path, "show")?;
        ensure!(
            show.status.success(),
            "{}",
            String::from_utf8_lossy(&show.stderr)
        );

        let resolved: Value = serde_json::from_slice(&show.stdout)?;
        let workspace = &resolved["workspace"];
        assert_eq!(workspace["pane_headers"], open, "{input}");
        assert_eq!(
            workspace["pane_headers_when_sidebar_hidden"], closed,
            "{input}"
        );

        if workspace["compact"] == true {
            assert_eq!(resolved["terminal"]["padding_x"], 8.0, "{input}");
            assert_eq!(resolved["terminal"]["padding_y"], 8.0, "{input}");
        }
    }

    Ok(())
}

#[test]
fn default_config_uses_xdg_and_ignores_relative_overrides() -> Result<()> {
    let home = tempfile::tempdir()?;
    let check = |override_dir: Option<&Path>| -> Result<String> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kade-desktop"));
        cmd.args(["config", "check"])
            .current_dir(home.path())
            .env("HOME", home.path())
            .env_remove("XDG_CONFIG_HOME");
        if let Some(dir) = override_dir {
            cmd.env("XDG_CONFIG_HOME", dir);
        }
        let output = cmd.output()?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    let write = |dir: &str, body: &str| -> Result<()> {
        let dir = home.path().join(dir);
        fs::create_dir_all(&dir)?;
        Ok(fs::write(dir.join("config.lua"), body)?)
    };
    let valid = "Valid Lua configuration.";
    write("Library/Application Support/Kade", "invalid lua")?;
    fs::create_dir_all(home.path().join(".config/kade"))?;
    fs::write(home.path().join(".config/kade/shortcuts.json"), "invalid")?;
    assert_eq!(check(None)?, "No configuration file. Using defaults.");
    write(".config/kade", "return {}")?;
    write("relative/kade", "invalid lua")?;
    assert_eq!(check(None)?, valid);
    assert_eq!(check(Some(Path::new("relative")))?, valid);
    assert_eq!(check(Some(Path::new("")))?, valid);
    write(".config/kade", "invalid lua")?;
    write("custom/kade", "return {}")?;
    assert_eq!(check(Some(&home.path().join("custom")))?, valid);
    Ok(())
}
