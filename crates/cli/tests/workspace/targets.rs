use crate::fixture::Host;
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowView;

const ABSENT_ID: &str = "1234567890abcdef1234567890abcdef";

#[track_caller]
fn unresolved(host: &Host, args: &[&str]) -> String {
    let output = host.command().args(args).output().unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(3), "{args:?}: {error}");
    assert!(output.stdout.is_empty(), "{args:?}");
    error
}

#[test]
fn names_and_full_ids_report_the_missing_target() {
    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new", "--", "sleep", "30"]);
    let tab_id = tab.id.to_string();

    for selector in ["absent", ABSENT_ID] {
        for (kind, args) in [
            ("session", &["session", "close", selector][..]),
            ("window", &["window", "close", selector]),
            ("block", &["block", "close", selector]),
            ("block", &["capture", selector]),
            ("block", &["tty", selector]),
            ("pane", &["window", "resize", &tab_id, selector, "50"]),
        ] {
            let error = unresolved(&host, args);
            assert_eq!(
                error,
                format!("Error: {kind} target {selector:?} not found\n")
            );
        }
    }

    assert_eq!(
        unresolved(&host, &["window", "inspect", "1", "--session", "absent"]),
        "Error: session target \"absent\" not found\n"
    );
    assert_eq!(
        host.json::<WindowView>(&["window", "inspect", &tab_id, "--json"])
            .id,
        tab.id
    );
}

#[test]
fn duplicate_targets_require_an_id_without_changing_the_workspace() {
    let host = Host::new();
    let first: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let second: SessionCreateReceipt = host.json(&["session", "new", "work"]);
    let first_id = first.id.to_string();
    let second_id = second.id.to_string();
    let error = unresolved(&host, &["session", "close", "WORK"]);
    assert!(
        error.contains("session target \"WORK\" is ambiguous"),
        "{error}"
    );
    assert!(
        error.contains(&first_id) && error.contains(&second_id),
        "{error}"
    );

    for session in [&first_id, &second_id] {
        let tab: WindowView = host.json(&[
            "window",
            "new",
            "--session",
            session,
            "--label",
            "Edit",
            "--",
            "sleep",
            "30",
        ]);
        host.run(&["window", "rename", &tab.id.to_string(), "Editor"]);
    }

    let tab: WindowView = host.json(&[
        "window",
        "inspect",
        "Editor",
        "--session",
        &first_id,
        "--json",
    ]);
    let tab_id = tab.id.to_string();
    let version = host.version();
    for (kind, selector, args) in [
        ("window", "EDITOR", &["window", "close", "EDITOR"][..]),
        ("block", "EDIT", &["block", "close", "EDIT"]),
        ("block", "EDIT", &["capture", "EDIT"]),
        ("pane", "EDIT", &["window", "resize", &tab_id, "EDIT", "50"]),
    ] {
        let error = unresolved(&host, args);
        assert!(
            error.contains(&format!("{kind} target {selector:?} is ambiguous")),
            "{error}"
        );
        assert!(error.contains("full"), "{error}");
    }
    assert_eq!(host.version(), version);
    host.run(&["capture", &tab.layout.blocks[0].to_string()]);
}

#[test]
fn diagnostics_escape_selectors_and_exclude_terminal_input() {
    let host = Host::new();
    let selector = "bad\x1b[31m\n\u{202e}selector";
    let input = "private-input-canary";
    let error = unresolved(&host, &["send", selector, input]);
    assert_eq!(
        error,
        format!("Error: block target {selector:?} not found\n")
    );
    assert_eq!(error.lines().count(), 1);
    assert!(!error.contains(['\x1b', '\u{202e}']));
    assert!(!error.contains(input));

    let long_selector = "a".repeat(65);
    let error = unresolved(&host, &["session", "inspect", &long_selector]);
    assert!(!error.contains(&long_selector));
}

#[test]
fn a_child_can_return_the_target_error_status() {
    let host = Host::new();
    let output = host
        .command()
        .args(["run", "--wait", "--", "/bin/sh", "-c", "exit 3"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stderr, b"");
    let handle = String::from_utf8(output.stdout).unwrap();
    let handle = handle.trim();
    assert!(handle.starts_with("job-"));

    let output = host.command().args(["wait", handle]).output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stderr, b"");
}
