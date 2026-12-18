use super::skill;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

#[test]
fn one_checkout_guide_serves_multiple_agents_without_installing_executable_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap();
    let home = repo.join("home");
    let nested = repo.join("src/bin");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&home).unwrap();
    let run = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_kade"))
            .env_clear()
            .current_dir(&nested)
            .env("HOME", &home)
            .env("PATH", &home)
            .args(["skill", action, "--agent", "all", "--project", "--json"])
            .output()
            .unwrap()
    };
    assert!(!run("setup").status.success());
    fs::write(repo.join(".git"), "gitdir: /worktree").unwrap();
    let result = run("setup");
    assert!(result.status.success(), "{result:?}");
    let output: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(output["scope"], "project");
    assert_eq!(output["files"].as_array().unwrap().len(), 2);
    for folder in [".claude", ".agents"] {
        assert!(repo.join(folder).join("skills/kade/SKILL.md").exists());
    }
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    assert!(!repo.join(".codex").exists());
    assert!(!repo.join(".claude/settings.local.json").exists());
    assert!(run("remove").status.success());
    fs::remove_dir_all(repo.join(".claude")).unwrap();
    symlink(&home, repo.join(".claude")).unwrap();
    assert!(!run("setup").status.success());
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    assert!(!repo.join(".agents/skills/kade/SKILL.md").exists());
}

#[test]
fn setup_keeps_explicit_naming_and_json_preview_reports_codex_review() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let run = |args: &[&str]| {
        let output = skill(home, args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let preview: Value =
        serde_json::from_str(&run(&["setup", "--agent", "codex", "--dry-run", "--json"])).unwrap();
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["files"][1]["review"], true);
    assert_eq!(fs::read_dir(home).unwrap().count(), 0);
    let guide = home.join(".agents/skills/kade/SKILL.md");
    let named = || {
        fs::read_to_string(&guide)
            .unwrap()
            .contains("--session-naming")
    };
    run(&["setup"]);
    assert!(!named());
    assert!(!home.join(".codex").exists());
    run(&["setup", "--agent", "codex", "--session-naming"]);
    assert!(named());
    run(&["setup", "--agent", "codex"]);
    assert!(named());
    assert!(run(&["show", "--session-naming"]).contains("\nThe user enabled task-based"));
    assert!(!run(&["show"]).contains("enabled task-based"));
    run(&["setup", "--session-naming=false"]);
    assert!(!named());
    fs::write(&guide, "local instructions").unwrap();
    for action in ["setup", "remove"] {
        assert!(!skill(home, &[action]).status.success());
        assert_eq!(fs::read_to_string(&guide).unwrap(), "local instructions");
    }
}
