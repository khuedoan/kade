//! Exercise live shells through independent connections to the workspace server.

#[path = "../support/desktop.rs"]
mod desktop;
mod viewer;

use anyhow::{Context as _, Result, ensure};
use desktop::Server;
use kade_client::terminal::Opening;
use kade_protocol::frame;
use kade_protocol::terminal::{Address, AttachMode};
use kade_transport::local::UnixStream as Stream;
use std::time::{Duration, Instant};

fn watch(mut stream: &Stream, needle: &[u8]) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while !seen.windows(needle.len()).any(|w| w == needle) {
        let (kind, bytes) = frame::read_frame(&mut stream)?;
        ensure!(kind == b'o', "Host sent {kind:?} before returning output");
        seen.extend(bytes);
        ensure!(
            seen.len() < 1024 * 1024 && Instant::now() < deadline,
            "Unexpected shell output"
        );
    }
    Ok(())
}

#[test]
fn closing_and_undoing_a_tab_preserves_its_shell_and_environment() -> Result<()> {
    use kade_protocol::api::catalog::{RestoreReceipt, WorkspaceSnapshot};
    use kade_protocol::api::window::WindowView;

    use std::thread;
    let host = Server::start()?;
    let run = |args: &[&str]| -> Result<String> {
        let output = host.command().args(args).output()?;
        ensure!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    };
    let tab: WindowView = serde_json::from_str(&run(&["window", "new"])?)?;
    let snapshot: WorkspaceSnapshot = serde_json::from_str(&run(&["api", "catalog"])?)?;
    let name = &snapshot
        .catalog
        .terminal(tab.layout.blocks[0])
        .unwrap()
        .name;
    let process = Opening::bind(
        &mut host.connect()?,
        Address::Lookup.open(AttachMode::Watch, name),
    )?;
    run(&["window", "close", &tab.id.to_string()])?;
    ensure!(
        Opening::bind(
            &mut host.connect()?,
            Address::Bound(process).open(AttachMode::Watch, name)
        )
        .is_err()
    );
    let restored: RestoreReceipt = serde_json::from_str(&run(&["undo"])?)?;
    assert_eq!(restored.windows, [tab]);
    assert_eq!(
        Opening::bind(
            &mut host.connect()?,
            Address::Bound(process).open(AttachMode::Watch, name)
        )?,
        process
    );
    let command = "echo $KADE_TERMINAL $TERM_PROGRAM";
    run(&["send", "--submit", name, command])?;
    let expected = format!("{name} Kade");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !run(&["capture", name])?.contains(&expected) {
        ensure!(
            Instant::now() < deadline,
            "Restored terminal did not execute input"
        );
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[test]
fn local_program_status_survives_reattach_and_clears_at_a_prompt() -> Result<()> {
    use kade_protocol::terminal::{Activity, Decoder, Event, Input, ProgramStatus};

    let name = "main";
    let host = Server::start()?;

    let attach = || -> Result<Stream> {
        let mut stream = host.connect()?;
        Opening::bind(&mut stream, Address::Lookup.open(AttachMode::Active, name))?;
        Ok(stream)
    };

    let status = |stream: &mut Stream, decoder: &mut Decoder| -> Result<ProgramStatus> {
        loop {
            let (kind, data) = frame::read_frame(stream)?;
            match decoder.receive(kind, data)? {
                Some(Event::Program(status)) => return Ok(status),
                Some(Event::Output(data) | Event::Replay(data)) => {
                    ensure!(!data.windows(7).any(|part| part == b"\x1b]7501;"));
                }
                Some(Event::Exited) => anyhow::bail!("Shell exited before its activity report"),
                _ => {}
            }
        }
    };

    let mut stream = attach()?;
    let mut decoder = Decoder::default();
    assert_eq!(
        status(&mut stream, &mut decoder)?.activity(),
        Activity::Idle
    );

    Input::Bytes(
        b"printf '\\033]7501;state=blocked:app=Build:kind=question:msg=UmVhZHk/\\007'\r".to_vec(),
    )
    .write(&mut stream)?;
    let blocked = status(&mut stream, &mut decoder)?;
    assert_eq!(blocked.activity(), Activity::Blocked);
    assert_eq!(blocked.heading(), Some("Build"));
    assert_eq!(blocked.activity_detail(), "Question for you · Ready?");

    drop(stream);
    let mut stream = attach()?;
    let mut decoder = Decoder::default();
    assert_eq!(
        status(&mut stream, &mut decoder)?.activity(),
        Activity::Blocked
    );

    Input::Bytes(b"printf '\\033]133;A\\033\\\\'\r".to_vec()).write(&mut stream)?;
    assert_eq!(
        status(&mut stream, &mut decoder)?.activity(),
        Activity::Idle
    );

    Input::Bytes(b"exit\r".to_vec()).write(&mut stream)?;

    Ok(())
}

#[test]
fn a_resize_signal_reaches_the_foreground_job_without_another_key() -> Result<()> {
    use kade_protocol::terminal::{GridSize, Input};

    let name = "main";
    let host = Server::start()?;
    let mut stream = host.connect()?;
    Opening::bind(&mut stream, Address::Lookup.open(AttachMode::Plain, name))?;

    Input::Bytes(
        b"exec /bin/sh -c 'trap \"stty size; exit\" WINCH; stty size; while :; do sleep 0.1; done'\r"
            .to_vec(),
    )
    .write(&mut stream)?;
    watch(&stream, b"24 80")?;

    Input::Fit(
        GridSize {
            columns: 132,
            rows: 43,
        }
        .try_into()
        .unwrap(),
    )
    .write(&mut stream)?;
    watch(&stream, b"43 132")?;

    Ok(())
}

#[test]
fn an_idle_pty_gets_in_band_resizes_without_another_key() -> Result<()> {
    use kade_protocol::terminal::{GridSize, Input};

    let name = "main";
    let host = Server::start()?;
    let mut stream = host.connect()?;
    Opening::bind(&mut stream, Address::Lookup.open(AttachMode::Active, name))?;

    loop {
        let (kind, _) = frame::read_frame(&mut stream)?;
        ensure!(kind != b'e', "Could not attach to the PTY");
        if kind == b'r' {
            break;
        }
    }

    Input::SnapshotApplied.write(&mut stream)?;

    Input::Bytes(b"stty raw -echo; printf '\\033[?2048h'; exec cat\r".to_vec())
        .write(&mut stream)?;

    let expect = |stream: &mut Stream, needle: &[u8]| -> Result<()> {
        let mut seen = Vec::new();
        while !seen.windows(needle.len()).any(|w| w == needle) {
            let (kind, bytes) = frame::read_frame(stream)?;
            ensure!(
                !matches!(kind, b'e' | b'x'),
                "PTY stopped before the resize"
            );

            if kind == b'o' {
                seen.extend(bytes);
            }
        }

        Ok(())
    };

    expect(&mut stream, b"\x1b[?2048h")?;

    Input::Fit(
        GridSize {
            columns: 132,
            rows: 43,
        }
        .try_into()
        .unwrap(),
    )
    .write(&mut stream)?;
    expect(&mut stream, b"\x1b[48;43;132;817;1188t")?;

    Input::Fit(
        GridSize {
            columns: 120,
            rows: 40,
        }
        .try_into()
        .unwrap(),
    )
    .write(&mut stream)?;
    expect(&mut stream, b"\x1b[48;40;120;760;1080t")?;

    Input::Fit(
        GridSize {
            columns: 120,
            rows: 30,
        }
        .try_into()
        .unwrap(),
    )
    .write(&mut stream)?;
    expect(&mut stream, b"\x1b[48;30;120;570;1080t")?;

    Ok(())
}

#[test]
fn a_bad_resume_cannot_displace_the_original_shell() -> Result<()> {
    use kade_protocol::terminal::{
        AttachRequest, BOUND, Decoder, Event, FocusMode, Input, RESUME, RESUMED, ResumeRequest,
    };

    let name = "main";
    let host = Server::start()?;

    let connect = || host.connect();

    let mut owner = connect()?;
    let process = Opening::bind(&mut owner, Address::Lookup.open(AttachMode::Active, name))?;
    let mut decoder = Decoder::default();
    while decoder.position().is_none() {
        let (op, data) = frame::read_frame(&mut owner)?;
        ensure!(!matches!(decoder.receive(op, data)?, Some(Event::Exited)));
    }

    Input::SnapshotApplied.write(&mut owner)?;
    let cursor = decoder.position().expect("complete screen");
    let mut unaddressed = connect()?;
    frame::write_frame(
        &mut unaddressed,
        RESUME,
        &cursor.request(name, FocusMode::Active),
    )?;
    assert_eq!(frame::read_frame(&mut unaddressed)?.0, b'e');

    let mut invalid = cursor.request(name, FocusMode::Active);
    invalid[0] = 2;

    for body in [
        Vec::new(),
        invalid,
        cursor.request("missing", FocusMode::Active),
    ] {
        let mut rejected = connect()?;
        let mut wire = vec![RESUME, 1];
        wire.extend(Address::encode(process));
        wire.extend(body);
        frame::write_frame(&mut rejected, BOUND, &wire)?;
        assert_eq!(frame::read_frame(&mut rejected)?.0, b'e');
    }

    let mut viewer = connect()?;
    Opening::bind(
        &mut viewer,
        AttachRequest::Resume {
            process,
            request: ResumeRequest {
                name,
                position: cursor,
                mode: FocusMode::Watch,
            },
        },
    )?;
    assert_eq!(
        frame::read_frame(&mut viewer)?,
        (RESUMED, cursor.encode().to_vec())
    );

    Input::Bytes(b"probe=alive; echo owner-$probe; exit\r".to_vec()).write(&mut owner)?;
    let mut output = Vec::new();
    let marker = b"owner-alive";
    while !output.windows(marker.len()).any(|bytes| bytes == marker) {
        let (op, bytes) = frame::read_frame(&mut viewer)?;
        ensure!(!matches!(op, b'e' | b'x'), "Shell exited before the reply");

        if op == b'o' {
            output.extend(bytes);
        }
    }

    Ok(())
}

#[test]
fn shell_state_survives_detaching_the_last_client() -> Result<()> {
    reattach(&Server::start()?)
}

#[test]
fn long_workspace_paths_support_reattachment_and_control() -> Result<()> {
    let server = Server::in_directory(&"runtime-".repeat(14))?;
    let check = server.command().args(["server", "check"]).output()?;
    ensure!(check.status.success(), "{check:?}");
    reattach(&server)
}

fn reattach(host: &Server) -> Result<()> {
    let name = "main";

    let connect = || -> Result<Stream> {
        let mut stream = host.connect()?;
        Opening::bind(&mut stream, Address::Lookup.open(AttachMode::Plain, name))
            .context("Send attach frame")?;
        Ok(stream)
    };

    let mut first = connect().context("Connect the first client")?;
    let (set, query) = (
        b"KADE_PROBE=alive; echo first-$KADE_PROBE\r".as_slice(),
        b"echo again-$KADE_PROBE\r".as_slice(),
    );

    frame::write_frame(&mut first, b'i', set).context("Set the shell variable")?;
    watch(&first, b"first-alive").context("Read output from the first client")?;
    drop(first);

    let mut second = connect().context("Connect the second client")?;
    watch(&second, b"first-alive").context("Read replay after reattachment")?;
    frame::write_frame(&mut second, b'i', query).context("Read the shell variable")?;
    watch(&second, b"again-alive").context("Read output after reattachment")?;

    frame::write_frame(&mut second, b'i', b"exit\r").context("Exit the shell")?;

    Ok(())
}
