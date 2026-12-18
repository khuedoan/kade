//! Check repeatable agent setup and preservation of existing user settings.

#![cfg(test)]

mod profile;

use serde_json::{Value, json};
use std::os::unix::fs as unix;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::{env, fs};

fn skill(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kade"))
        .env_clear()
        .envs(env::var_os("LLVM_PROFILE_FILE").map(|path| ("LLVM_PROFILE_FILE", path)))
        .env("HOME", home)
        .env("PATH", home.join("bin"))
        .arg("skill")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn setup_is_repeatable_and_removal_preserves_other_hooks() {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let setup = |args: &[&str]| {
        let out = skill(root, args);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };

    let status = setup(&["status", "--agent", "all"]);
    assert_eq!(status.matches("Setup required").count(), 8);
    let dry = setup(&["setup", "--agent", "all", "--dry-run"]);
    assert!(dry.contains("extensions/kade.ts"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);

    let user_hook = json!({
        "hooks": [{"type": "command", "command": "echo test"}],
    });
    let existing = json!({
        "hooks": {"SessionStart": [user_hook]},
        "other": "keep",
    });
    let path = root.join(".claude/settings.json");
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(&path, existing.to_string()).unwrap();

    let detected = setup(&["setup"]);
    assert!(detected.contains(".claude/skills/kade/SKILL.md"));
    assert!(!detected.contains("codex"));

    setup(&["setup", "--agent=all"]);
    let status = setup(&["status", "--agent", "codex"]);
    assert_eq!(status.matches("Installed").count(), 2);
    let guide = setup(&["show"]);
    assert!(guide.contains("kade whoami --json"));
    let installed = fs::read_to_string(root.join(".agents/skills/kade/SKILL.md")).unwrap();
    assert!(installed.contains("kade skill show"));
    assert!(!installed.contains(&guide));

    for file in [&path, &root.join(".agents/skills/kade/SKILL.md")] {
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{}", file.display());
    }

    let second = setup(&["setup", "--agent", "all"]);
    assert_eq!(second.matches("Unchanged").count(), 8);

    let settings = || serde_json::from_str::<Value>(&fs::read_to_string(&path).unwrap()).unwrap();
    let current = settings();
    assert_eq!(
        current["hooks"]["SessionStart"].as_array().unwrap().len(),
        2
    );
    let command = &current["hooks"]["SessionStart"][1]["hooks"][0]["command"];
    assert_eq!(current["hooks"]["Stop"][0]["hooks"][0]["command"], *command);

    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    unix::symlink(env!("CARGO_BIN_EXE_kade"), bin.join("kade")).unwrap();
    let socket = root.join("terminal.sock");
    let _listener = UnixListener::bind(&socket).unwrap();

    let hook = |command: &Value, pane: &str| {
        let mut child = Command::new("/bin/sh")
            .args(["-c", command.as_str().unwrap()])
            .env("KADE_SOCKET", &socket)
            .env("KADE_BLOCK", pane)
            .env("PATH", &bin)
            .env_remove("OSC7577_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();

        if !pane.is_empty() {
            child.stdin.take().unwrap().write_all(
                br#"{"hook_event_name":"SessionStart","session_id":"unused","transcript_path":"/tmp/test.jsonl","cwd":"/tmp"}"#,
            ).unwrap();
        }

        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };

    let codex = serde_json::from_slice::<Value>(&fs::read(root.join(".codex/hooks.json")).unwrap())
        .unwrap();
    let start = &codex["hooks"]["SessionStart"][0]["hooks"][0]["command"];
    assert_eq!(codex["hooks"]["Stop"][0]["hooks"][0]["command"], *start);
    for command in [command, start] {
        assert_eq!(hook(command, ""), "");
        assert_eq!(hook(command, "untrusted input"), "");
        let id = "0123456789abcdef0123456789abcdef";
        let ctx: Value = serde_json::from_str(&hook(command, id)).unwrap();
        let body = &ctx["hookSpecificOutput"];
        assert_eq!(body["hookEventName"], "SessionStart");
        assert!(body["additionalContext"].as_str().unwrap().contains(id));
    }

    setup(&["remove", "--agent", "all", "--dry-run"]);
    assert!(root.join(".agents/skills/kade/SKILL.md").is_file());

    setup(&["remove", "--agent", "all"]);
    assert_eq!(settings(), existing);

    for path in [
        ".agents/skills/kade/SKILL.md",
        ".codex/hooks.json",
        ".pi/agent/extensions/kade.ts",
        ".config/opencode/plugins/kade.js",
    ] {
        assert!(!root.join(path).exists());
    }

    setup(&["remove", "--agent", "all"]);
}

#[test]
fn setup_preserves_conflicting_files_and_rejects_malformed_settings_before_writing() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let path = root.join(".codex/hooks.json");
    fs::create_dir(path.parent().unwrap()).unwrap();

    for invalid in [
        "broken",
        "[]",
        r#"{"hooks":false}"#,
        r#"{"hooks":{"SessionStart":{}}}"#,
        r#"{"hooks":{"Stop":{}}}"#,
    ] {
        fs::write(&path, invalid).unwrap();
        assert!(!skill(root, &["setup", "--agent", "all"]).status.success());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        assert!(!root.join(".claude").exists());
        assert!(!root.join(".agents").exists());
    }

    let file = root.join(".pi/agent/extensions/kade.ts");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "existing plugin").unwrap();

    for op in ["setup", "remove"] {
        assert!(!skill(root, &[op, "--agent", "pi"]).status.success());
        assert_eq!(fs::read_to_string(&file).unwrap(), "existing plugin");
    }
}

#[test]
fn removal_leaves_unrelated_settings_byte_for_byte() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let path = root.join(".claude/settings.json");
    fs::create_dir(path.parent().unwrap()).unwrap();

    for original in [
        "{ }\n",
        r#"{ "hooks": {} }"#,
        r#"{ "hooks": false }"#,
        r#"{ "hooks": { "Stop": [], "SessionStart": {} } }"#,
        r#"{ "hooks": { "SessionStart": [{ "command": "user" }] } }"#,
    ] {
        fs::write(&path, original).unwrap();
        let out = skill(root, &["remove", "--agent=claude", "--agent", "claude"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8(out.stdout)
                .unwrap()
                .matches("Unchanged")
                .count(),
            2
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
fn removal_cleans_duplicate_hooks_without_pruning_preexisting_empty_events() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let path = root.join(".claude/settings.json");
    fs::create_dir(path.parent().unwrap()).unwrap();
    let setup = skill(root, &["setup", "--agent", "claude"]);
    assert!(setup.status.success(), "{setup:?}");
    let installed: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let hook = &installed["hooks"]["SessionStart"][0];
    let before = json!({
        "hooks": {
            "SessionStart": [hook, hook],
            "Stop": [],
        },
    });
    fs::write(&path, before.to_string()).unwrap();

    let out = skill(root, &["remove", "--agent", "claude"]);
    assert!(out.status.success(), "{out:?}");
    let after: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(after, json!({"hooks": {"Stop": []}}));
}

#[test]
fn rejects_unknown_skill_operations_and_agents() {
    let home = tempfile::tempdir().unwrap();
    for args in [["uninstall", "--dry-run"], ["setup", "--agent=claude-code"]] {
        assert!(!skill(home.path(), &args).status.success());
    }
}
