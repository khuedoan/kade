use crate::fixture::{self, Host, Process};
use kade_protocol::api::activity::PaneActivity;
use kade_protocol::api::framing::{ACTIVITY_CATALOG, CATALOG_SUBSCRIBE};
use kade_protocol::api::window::WindowView;
use kade_protocol::frame;
use kade_protocol::terminal::{Activity, AttachMode, ProgramStatus, USER_INPUT};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, thread};

#[test]
fn private_prompts_keep_the_program_status_for_late_viewers() {
    fn status(stream: &mut UnixStream) -> ProgramStatus {
        loop {
            let (op, bytes) = frame::read_frame(stream).unwrap();
            assert!(!matches!(op, b'e' | b'x'), "{bytes:?}");
            if op == b'm' {
                return serde_json::from_slice(&bytes).unwrap();
            }
        }
    }

    let host = Host::new();
    let job = host.job(
        r#"cd "$1"
stty icanon -echo
printf '\033]7501;state=blocked:app=prompt:kind=auth:private_input=false\007'
: > ready
IFS= read -r line
printf '%s' "$line" > answer
stty echo
sleep 30"#,
        &[],
    );
    fixture::wait_for("echo disabled", || {
        host.path("ready").exists().then_some(())
    });

    let mut editor = host.attach(AttachMode::Active, &job);
    let mut first = status(&mut editor);
    assert!(first.private_input);
    if first.heading().is_none() {
        first = status(&mut editor);
    }
    assert_eq!(first.heading(), Some("prompt"));
    assert!(first.private_input);

    let mut viewer = host.attach(AttachMode::Watch, &job);
    let attached = status(&mut viewer);
    assert_eq!(attached.activity(), Activity::Blocked);
    assert!(attached.private_input);

    frame::write_frame(&mut editor, USER_INPUT, b"sample\n").unwrap();

    for stream in [&mut editor, &mut viewer] {
        let restored = status(stream);
        assert!(!restored.private_input);
        assert_eq!(restored.heading(), Some("prompt"));
        assert_eq!(restored.activity(), Activity::Blocked);
    }

    assert_eq!(fs::read(host.path("answer")).unwrap(), b"sample");
}

#[test]
fn metadata_tracks_unattached_shells_and_clears_on_reset() {
    use kade_protocol::api::activity::{ActivityDecoder, ActivityUpdate};

    let host = Host::new();
    let name = host.job(
        r#"printf '\033]2;nvim Cargo.toml\007\033]7;file:///src/kade%%20dev\007'
        : > "$1/ready"
        while [ ! -f "$1/reset" ]; do sleep .03; done
        printf '\033c\033]2;zsh\007'
        sleep 30"#,
        &[],
    );
    fixture::wait_for("shell title", || host.path("ready").exists().then_some(()));
    let process = fixture::observe(&host.socket)().0.process(&name).unwrap();
    let mut stream = host.open(CATALOG_SUBSCRIBE, ACTIVITY_CATALOG);
    let mut decoder = ActivityDecoder::default();
    let mut next = |title: &str| loop {
        let (op, bytes) = frame::read_frame(&mut stream).unwrap();
        if let Some(ActivityUpdate::Metadata(report)) = decoder.receive(op, &bytes).unwrap()
            && let Some(row) = report
                .terminals
                .into_iter()
                .find(|r| r.address == process && r.title.as_deref() == Some(title))
        {
            break row;
        }
    };
    assert_eq!(
        next("nvim Cargo.toml").directory.as_deref(),
        Some("/src/kade dev")
    );
    fs::write(host.path("reset"), []).unwrap();
    assert_eq!(next("zsh").directory, None);
}

#[test]
fn activity_reports_and_clears_status_for_detached_programs() {
    let host = Host::new();
    let mut stream = host.open(CATALOG_SUBSCRIBE, ACTIVITY_CATALOG);
    let mut snapshot = || {
        let mut rows = Vec::<PaneActivity>::new();
        loop {
            match frame::read_frame(&mut stream).unwrap() {
                (b'h' | b'm' | b'z', _) => (),
                (b'a', row) => rows.push(serde_json::from_slice(&row).unwrap()),
                (b'x', _) => return rows,
                frame => panic!("Unexpected activity frame {frame:?}"),
            }
        }
    };
    assert_eq!(snapshot().len(), 0);

    let launch = |state: &str| {
        let script = concat!(
            "printf '\\033]7501;state=%s:app=build:progress=50\\007' \"$1\"; ",
            "while [ ! -f \"$2\" ] && [ -d \"${2%/*}\" ]; do sleep .03; done; ",
            "printf '\\033]133;A\\007'; ",
            "while [ ! -f \"$3\" ] && [ -d \"${3%/*}\" ]; do sleep .03; done",
        );

        host.run(&[
            "run",
            "--",
            "/bin/sh",
            "-c",
            script,
            "activity-fixture",
            state,
            host.path("prompt").to_str().unwrap(),
            host.path("finish").to_str().unwrap(),
        ])
        .trim()
        .to_owned()
    };

    let working = launch("working");
    let blocked = launch("blocked");
    let rows = fixture::wait_for("both detached activity reports", || {
        let rows = snapshot();
        (rows.len() == 2).then_some(rows)
    });

    assert_eq!(
        rows.iter()
            .map(|row| (row.activity, row.pane.as_str()))
            .collect::<Vec<_>>(),
        [
            (Activity::Working, working.as_str()),
            (Activity::Blocked, blocked.as_str()),
        ]
    );
    let catalog = fixture::observe(&host.socket)().0;
    for row in &rows {
        assert_eq!(Some(row.address), catalog.process(&row.pane));
    }
    assert!(rows[0].summary.contains("50%"), "{rows:?}");
    assert!(
        rows.iter()
            .all(|row| row.title.starts_with("Job ") && row.title != row.pane)
    );

    let terminals = host.run(&["terminals"]);
    for name in [&working, &blocked] {
        let row = terminals
            .lines()
            .find(|row| row.split_whitespace().next() == Some(name.as_str()))
            .expect("reported terminal is alive");
        assert_eq!(row.split_whitespace().nth(2), Some("0"));
    }

    fs::write(host.path("prompt"), []).unwrap();
    fixture::wait_for("both reports to clear", || {
        snapshot().is_empty().then_some(())
    });
    fs::write(host.path("finish"), []).unwrap();
}

#[test]
fn cli_activity_watch_emits_complete_snapshots() {
    use std::io::BufRead as _;

    let host = Host::new();
    let mut watch = Process(
        host.command()
            .args(["activity", "watch"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );

    let stream = BufReader::new(watch.0.stdout.take().unwrap());
    let (publish, receive) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in stream.lines() {
            if publish.send(line).is_err() {
                break;
            }
        }
    });

    let next_snapshot = || -> Vec<PaneActivity> {
        let line = receive
            .recv_timeout(Duration::from_secs(5))
            .expect("Activity watch did not print a snapshot")
            .unwrap();
        serde_json::from_str(&line).unwrap()
    };
    assert_eq!(next_snapshot().len(), 0);

    let tab: WindowView = host.json(&["window", "new"]);
    let name = host.name(tab.layout.blocks[0]);
    let pane = name.as_str();
    let report = |pane, state| {
        host.run(&[
            "send",
            "--submit",
            pane,
            &format!("printf '\\033]7501;state={state}\\007'"),
        ]);
    };

    report("main", "idle");
    let idle = next_snapshot();
    assert_eq!(idle.len(), 1);
    assert_eq!(idle[0].pane, "main");
    assert_eq!(idle[0].activity, Activity::Idle);

    report("main", "clear");
    assert_eq!(next_snapshot().len(), 0);

    report("main", "working");
    let rows = next_snapshot();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].pane, "main");
    assert_eq!(rows[0].title, "Main");
    assert_eq!(rows[0].activity, Activity::Working);

    report(pane, "blocked");
    let rows = next_snapshot();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].pane, pane);
    assert_eq!(rows[0].title, "Shell 1");
    assert_eq!(rows[0].tab.as_deref(), Some(tab.layout.name.as_str()));
    assert_eq!(rows[0].activity, Activity::Blocked);
    assert_eq!(rows[1].pane, "main");

    report("main", "clear");
    assert_eq!(next_snapshot(), rows[..1]);
    report(pane, "clear");
    assert_eq!(next_snapshot().len(), 0);

    drop(watch);
    reader.join().unwrap();
}

#[test]
fn renaming_a_tab_keeps_the_terminal_version_for_late_subscribers() {
    use kade_protocol::api::activity::{ActivityDecoder, ActivityUpdate};

    let host = Host::new();
    let tab: WindowView = host.json(&["window", "new", "--", "sleep", "30"]);
    let subscribe = || {
        let mut stream = host.open(CATALOG_SUBSCRIBE, ACTIVITY_CATALOG);
        let mut decoder = ActivityDecoder::default();
        loop {
            let (op, bytes) = frame::read_frame(&mut stream).unwrap();
            if let Some(ActivityUpdate::Metadata(report)) = decoder.receive(op, &bytes).unwrap() {
                break (stream, report);
            }
        }
    };

    let (_first, before) = subscribe();
    assert!(
        before
            .terminals
            .iter()
            .any(|row| tab.layout.blocks.contains(&row.address.block))
    );
    host.run(&["window", "rename", &tab.id.to_string(), "Renamed"]);
    let (_second, after) = subscribe();
    assert_eq!(after.terminals, before.terminals);
    assert_eq!(after.version, before.version);
}

#[test]
fn two_metadata_subscribers_follow_a_job_without_screen_attachments() {
    use kade_protocol::api::activity::{ActivityDecoder, ActivityUpdate, TerminalProgress};
    use std::time::Instant;

    let host = Host::new();
    let name = host.job(
        r#"printf '\033]7501;state=working:app=build:progress=18\007\033]9;4;1;42\007'
        : > "$1/ready"
        while [ ! -f "$1/next" ]; do sleep .03; done
        printf '\033]9;4;0\007'
        exec sleep 30"#,
        &[],
    );
    fixture::wait_for("program status", || {
        host.path("ready").exists().then_some(())
    });
    let process = fixture::observe(&host.socket)().0.process(&name).unwrap();
    let mut subscribers = [(); 2].map(|()| {
        (
            host.open(CATALOG_SUBSCRIBE, ACTIVITY_CATALOG),
            ActivityDecoder::default(),
        )
    });
    let read = |stream: &mut UnixStream, decoder: &mut ActivityDecoder, percent| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (op, data) = frame::read_frame(stream).unwrap();
            assert!(Instant::now() < deadline, "missing progress: {percent}");
            if let Some(ActivityUpdate::Metadata(report)) = decoder.receive(op, &data).unwrap()
                && let Some(row) = report
                    .terminals
                    .into_iter()
                    .find(|row| row.address == process)
                && row.progress == Some(TerminalProgress::Running(percent))
                && row.foreground.is_some()
            {
                assert_eq!(row.status, Some(Activity::Working));
                assert_eq!(row.program.as_deref(), Some("build"));
                break (report.version, row);
            }
        }
    };
    let first = subscribers
        .each_mut()
        .map(|(stream, decoder)| read(stream, decoder, 42));
    assert_eq!(first[0], first[1]);
    fs::write(host.path("next"), []).unwrap();
    let second = subscribers
        .each_mut()
        .map(|(stream, decoder)| read(stream, decoder, 18));
    assert_eq!(second[0], second[1]);
    assert!(second[0].0.follows(first[0].0));
}
