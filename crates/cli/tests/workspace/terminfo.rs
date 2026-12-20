use crate::fixture::{self, Host};
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

fn advertises_standard_entry(host: &Host, alias: &str, term: &str) -> bool {
    let output = Command::new("ssh")
        .env("TERM", term)
        .args(["-G", "-F"])
        .arg(host.path(".ssh/config"))
        .arg(alias)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .any(|s| s == "setenv TERM=xterm-256color")
}

#[test]
fn installation_is_opt_in_and_existing_ssh_settings_survive_removal() {
    let host = Host::new();
    let account = host.path(".ssh/config");
    let guard = host.path("config/kade/ssh_config");
    let status = || host.json::<Value>(&["terminfo", "status", "--json"]);
    let check_term = |term: &str| {
        host.run(&[
            "run",
            "--wait",
            "--",
            "/bin/sh",
            "-c",
            r#"test "$TERM" = "$1""#,
            "test",
            term,
        ]);
    };
    assert_eq!(status()["term"], "xterm-256color");
    let plan = host.json::<Value>(&["terminfo", "setup", "--dry-run", "--json"]);
    assert_eq!(plan["changes"].as_array().unwrap().len(), 3);
    assert!(!account.exists() && !guard.exists() && !host.path(".terminfo").exists());
    host.run(&["terminfo", "setup", "--entry-only"]);
    assert!(status()["entry"].is_string());
    let entry = Command::new("infocmp")
        .args(["-x", "-1", "-A"])
        .arg(host.path(".terminfo"))
        .arg("xterm-kade")
        .output()
        .unwrap();
    assert!(entry.status.success(), "{entry:?}");
    let text = String::from_utf8(entry.stdout).unwrap();
    for capability in ["Sync=", "Smulx=", "Setulc=", "Pst="] {
        assert!(text.contains(capability), "missing {capability}");
    }
    assert!(!host.path(".terminfo/x/xterm-ghostty").exists());
    assert!(!host.path(".terminfo/78/xterm-ghostty").exists());
    assert!(!guard.exists() && !account.exists());
    check_term("xterm-256color");

    fs::create_dir_all(account.parent().unwrap()).unwrap();
    let original = "Host build\n    Hostname build.example\n";
    fs::write(&account, original).unwrap();
    host.run(&["terminfo", "setup"]);
    assert_eq!(status()["term"], "xterm-kade");
    assert_eq!(
        host.json::<Value>(&["terminfo", "setup", "--json"])["changes"],
        json!([])
    );
    assert!(advertises_standard_entry(&host, "build", "xterm-kade"));
    assert!(!advertises_standard_entry(&host, "build", "xterm-256color"));
    check_term("xterm-kade");

    let override_status = host
        .command()
        .env("KADE_TERM", "vt100")
        .args(["terminfo", "status", "--json"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&override_status.stdout).unwrap()["term"],
        "vt100"
    );
    host.run(&["terminfo", "remove"]);
    host.run(&["terminfo", "remove"]);
    assert_eq!(fs::read_to_string(&account).unwrap(), original);
    assert!(!guard.exists());
    assert!(status()["entry"].is_string());
    check_term("xterm-256color");
}

#[test]
fn ssh_install_only_records_the_alias_after_the_remote_compiler_succeeds() {
    let host = Host::new();
    host.run(&["terminfo", "setup"]);
    let bin = host.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("ssh");
    let install = |destination: &str| {
        host.command()
            .env("PATH", fixture::search_path(&[&bin]))
            .args(["terminfo", "host", "install", destination])
            .output()
            .unwrap()
    };
    let hosts = || host.json::<Value>(&["terminfo", "host", "list", "--json"]);
    fixture::write_executable(&script, "#!/bin/sh\nexit 1\n");
    assert!(!install("user@build").status.success());
    assert_eq!(hosts(), json!([]));
    fixture::write_executable(
        &script,
        r#"#!/bin/sh
for command in "$@"; do :; done
tee "$HOME/received" | HOME="$HOME/remote" /bin/sh -c "$command"
"#,
    );
    assert!(!install("-oProxyCommand=false").status.success());
    assert!(!install("a,!untrusted").status.success());
    assert!(!host.path("received").exists());
    assert!(install("user@Build").status.success());
    assert_eq!(
        fs::read_to_string(host.path("received")).unwrap(),
        host.run(&["terminfo", "show"])
    );
    assert!(
        Command::new("infocmp")
            .arg("-A")
            .arg(host.path("remote/.terminfo"))
            .arg("xterm-kade")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(hosts(), json!(["build"]));
    assert!(!advertises_standard_entry(&host, "build", "xterm-kade"));
    assert!(advertises_standard_entry(&host, "new-build", "xterm-kade"));
    host.run(&["terminfo", "host", "forget", "BUILD"]);
    assert_eq!(hosts(), json!([]));
    assert!(advertises_standard_entry(&host, "build", "xterm-kade"));
}

#[test]
fn setup_preserves_symlinks_and_unrecognized_guard_files() {
    let host = Host::new();
    let config = host.path(".ssh/config");
    let target = host.path("declarative");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&target, "Host *\n").unwrap();
    symlink(&target, &config).unwrap();
    let rejected = || {
        assert!(
            !host
                .command()
                .args(["terminfo", "setup"])
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    rejected();
    assert!(config.is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "Host *\n");
    fs::remove_file(&config).unwrap();
    let guard = host.path("config/kade/ssh_config");
    fs::create_dir_all(guard.parent().unwrap()).unwrap();
    fs::write(&guard, "User me\n").unwrap();
    rejected();
    assert!(!config.exists());
    assert_eq!(fs::read_to_string(&guard).unwrap(), "User me\n");
}
