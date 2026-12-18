use crate::fixture::{Host, Process};
use kade_protocol::api::block::{BlockDescriptor, BlockMetadata, TerminalBinding};
use kade_protocol::api::session::{SessionCreateReceipt, SessionView};
use kade_protocol::api::window::WindowView;
use portable_pty::PtySize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use std::fs::File;
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Stdio;
use std::thread;
use unicode_width::UnicodeWidthStr as _;

const LISTS: &[(&[&str], &[&str])] = &[
    (&["list"], &["ID", "LABEL"]),
    (&["session", "list"], &["ID", "LABEL"]),
    (
        &["window", "list"],
        &["ID", "LABEL", "#", "BLOCKS", "ACTIVE", "SESSION"],
    ),
    (
        &["block", "list"],
        &["ID", "LABEL", "KIND", "WINDOW", "PLACEMENT", "SESSION"],
    ),
];

fn terminal_output(host: &Host, args: &[&str], columns: u16) -> String {
    let pair = portable_pty::native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: columns,
            ..PtySize::default()
        })
        .unwrap();
    let mut tty = File::options()
        .read(true)
        .write(true)
        .open(pair.master.tty_name().unwrap())
        .unwrap();
    let mut child = Process(
        host.command()
            .args(args)
            .stdin(Stdio::null())
            .stdout(tty.try_clone().unwrap())
            .spawn()
            .unwrap(),
    );
    let reader = pair.master.try_clone_reader().unwrap();
    let drain = thread::spawn(move || {
        let mut output = Vec::new();
        BufReader::new(reader).read_until(0, &mut output).unwrap();
        output
    });
    let status = child.wait(&format!("list {args:?} with stdout on a PTY"));
    tty.write_all(b"\0").unwrap();
    let mut output = drain.join().unwrap();
    assert!(status.success(), "{args:?}");
    assert_eq!(output.pop(), Some(0));
    String::from_utf8(output).unwrap().replace("\r\n", "\n")
}

fn check_headers(output: &str, headings: &[&str]) {
    assert_eq!(
        output
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
        headings,
        "{output}"
    );
}

fn formats<T: DeserializeOwned + PartialEq + Debug>(host: &Host, args: &[&str]) -> Vec<T> {
    let redirected = host.run(args);
    let records: Vec<T> = redirected
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let explicit = [args, &["--json"]].concat();
    let json: Vec<T> = host.json(&explicit);
    assert_eq!(json, records, "{args:?}");
    json
}

#[test]
fn lists_show_a_table_at_a_terminal_and_keep_redirected_records() {
    let host = Host::new();
    let work: SessionCreateReceipt = host.json(&["session", "new", "Work"]);
    let window: WindowView =
        host.json(&["window", "new", "--session", "Work", "--label", "editor"]);
    host.run(&["window", "rename", &window.id.to_string(), "Notes"]);
    let detached: TerminalBinding = host.json(&["block", "new", "Work"]);
    host.run(&["block", "rename", &detached.name, "background"]);
    host.run(&[
        "block",
        "new",
        "Work",
        "--kind",
        "filesystem",
        "--root",
        host.root().to_str().unwrap(),
    ]);

    let sessions = formats::<SessionView>(&host, &["list"]);
    assert_eq!(
        sessions,
        formats::<SessionView>(&host, &["session", "list"])
    );
    assert!(
        sessions
            .iter()
            .any(|row| row.id == work.id && row.name == "Work")
    );
    assert_eq!(host.run(&["ls"]), host.run(&["list"]));

    let windows = formats::<WindowView>(&host, &["window", "list", "--session", "Work"]);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].id, window.id);
    assert_eq!(windows[0].layout.name, "Notes");
    let blocks = formats::<BlockDescriptor>(&host, &["block", "list", "--session", "Work"]);
    assert_eq!(blocks.len(), 3);
    assert!(
        blocks
            .iter()
            .any(|row| row.block == detached.process.block && row.session == Some(work.id))
    );
    assert!(blocks.iter().any(|row| {
        matches!(&row.metadata, BlockMetadata::Terminal { location: Some(location), .. } if location.window == window.id)
    }));

    for &(args, headings) in LISTS {
        let table = terminal_output(&host, args, 80);
        check_headers(&table, headings);
        assert_eq!(table, host.run(&[args, &["--table"]].concat()));
        assert_eq!(
            terminal_output(&host, &[args, &["--json"]].concat(), 80),
            host.run(&[args, &["--json"]].concat())
        );
    }
    let table = terminal_output(&host, &["window", "list", "--session", "Work"], 120);
    assert_eq!(table.lines().count(), 2);
    assert!(table.lines().nth(1).unwrap().split_whitespace().eq([
        &window.id.to_string(),
        "Notes",
        "1",
        "1",
        "*",
        "Work",
    ]));
    let table = host.run(&["block", "list", "--session", "Work", "--table"]);
    for (label, placement) in [
        ("editor", "placed"),
        ("background", "detached"),
        ("filesystem", "detached"),
    ] {
        assert!(
            table
                .lines()
                .any(|line| line.split_whitespace().any(|cell| cell == label)
                    && line.split_whitespace().any(|cell| cell == placement)),
            "{table}"
        );
    }
    assert!(
        host.run(&["terminals"])
            .starts_with("name\tpid\tattachments\n")
    );
}

#[test]
fn empty_lists_keep_the_format_and_reject_conflicting_flags() {
    let host = Host::new();
    host.run(&["block", "close", "main"]);

    for &(args, headings) in LISTS {
        assert!(host.run(args).is_empty(), "{args:?}");
        assert_eq!(host.run(&[args, &["--json"]].concat()), "[]\n");
        let table = terminal_output(&host, args, 80);
        check_headers(&table, headings);
        assert_eq!(table.lines().count(), 1);
        assert_eq!(table, host.run(&[args, &["--table"]].concat()));

        let result = host
            .command()
            .args(args)
            .args(["--json", "--table"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(result.stdout, b"");
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(
            error.contains("--json") && error.contains("--table"),
            "{error}"
        );
    }
}

#[test]
fn a_narrow_terminal_fits_wide_labels_and_removes_display_controls() {
    let host = Host::new();
    let name = "前\u{202e}後界界界界界界界界界界界界界界";
    let work: SessionCreateReceipt = host.json(&["session", "new", name]);
    let hearts: SessionCreateReceipt = host.json(&["session", "new", &"♥\u{fe0f}".repeat(9)]);
    let table = terminal_output(&host, &["session", "list"], 49);
    assert!(table.lines().all(|line| line.width() <= 49), "{table}");
    let row = table
        .lines()
        .find(|line| line.starts_with(&work.id.to_string()))
        .unwrap();
    assert!(row.contains("前�後") && row.ends_with('…'), "{row}");
    let row = table
        .lines()
        .find(|line| line.starts_with(&hearts.id.to_string()))
        .unwrap();
    assert!(row.contains("♥\u{fe0f}") && row.ends_with('…'), "{row}");
    assert!(!table.contains('\u{202e}'));
    let rows = formats::<SessionView>(&host, &["session", "list"]);
    assert!(rows.iter().any(|row| row.id == work.id && row.name == name));
}
