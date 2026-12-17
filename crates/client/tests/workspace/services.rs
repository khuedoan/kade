use anyhow::Result;
use kade_client::Error;
use kade_client::host::Host;

use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{COMMAND, PROBE, read_command};
use kade_protocol::api::request::{ApiRequest, FilesystemRequest, TerminalRequest};
use kade_protocol::frame;
use kade_protocol::terminal::Address;
use serde_json::{Value, json};
use std::io::Write as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;
use std::{slice, thread};

pub(super) fn command(mut socket: &UnixStream) -> Result<ApiRequest> {
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    assert_eq!(
        frame::read_frame(&mut socket)?,
        (PROBE, WORKSPACE_PROTOCOL.to_be_bytes().to_vec()),
        "client skipped discovery"
    );
    let info = json!({
        "protocol": WORKSPACE_PROTOCOL, "epoch": "1".repeat(32),
        "host_build": {"version": "1.0"}
    });
    frame::write_frame(&mut socket, PROBE, &serde_json::to_vec(&info)?)?;
    let (kind, bytes) = frame::read_frame(&mut socket)?;
    assert_eq!(kind, COMMAND, "expected a workspace command");
    read_command(&mut socket, bytes).map_err(Into::into)
}

fn reply<T>(
    records: &[Value],
    request: impl FnOnce(&Host) -> kade_client::Result<T>,
) -> Result<(ApiRequest, kade_client::Result<T>)> {
    let path = tempfile::tempdir()?;
    let listener = UnixListener::bind(path.path().join("tty.sock"))?;
    let host = Host::directory(path.path())?;
    thread::scope(|scope| {
        let peer = scope.spawn(|| -> Result<ApiRequest> {
            let (mut socket, _) = listener.accept()?;
            let command = command(&socket)?;
            let mut wire = Vec::new();
            for record in records {
                frame::write_message(&mut wire, b'm', &serde_json::to_vec(record)?)?;
            }
            frame::write_frame(&mut wire, b'x', &[])?;
            socket.write_all(&wire)?;
            Ok(command)
        });
        let response = request(&host);
        Ok((peer.join().expect("workspace peer panicked")?, response))
    })
}

#[test]
fn discovered_ports_belong_to_the_requested_process_and_are_usable() -> Result<()> {
    let process = Address::decode(&[1; 48])?;
    let list = |host: &Host| host.listeners(process);
    let service = json!({"port": 9090, "pid": 42, "process": "cargo"});
    let (cmd, ports) = reply(&[json!([service])], list)?;
    assert!(
        matches!(cmd, ApiRequest::Terminal(TerminalRequest::Ports { terminal: id }) if id == process)
    );
    let ports = ports?;
    assert_eq!(ports[0].port.get(), 9090);
    assert_eq!(ports[0].process, "cargo");

    let many = Value::Array(vec![service; 65]);
    assert!(matches!(reply(&[many], list)?.1, Err(Error::ResponseLimit)));
    let zero = json!([{"port": 0, "pid": 1, "process": "cargo"}]);
    assert!(matches!(reply(&[zero], list)?.1, Err(Error::Json(_))));
    let hidden = json!([{"port": 9090, "pid": 1, "process": "\ncargo"}]);
    assert!(matches!(
        reply(&[hidden], list)?.1,
        Err(Error::UnexpectedReply)
    ));
    Ok(())
}

#[test]
fn directory_listings_match_the_file_request_and_contain_only_children() -> Result<()> {
    let list = |host: &Host| host.list_directory("~".into(), true);
    let root = json!({"path":"/home/dev","names":["src"],"truncated":false});
    let mut complete = root.clone();
    complete["files"] = json!(["build.rs"]);
    let (cmd, directory) = reply(slice::from_ref(&complete), list)?;
    assert!(
        matches!(cmd, ApiRequest::Filesystem(FilesystemRequest::List { path, include_files: true }) if path == "~")
    );
    let directory = directory?;
    assert_eq!(directory.names, ["src"]);
    assert_eq!(directory.files.unwrap(), ["build.rs"]);
    assert!(matches!(
        reply(slice::from_ref(&root), list)?.1,
        Err(Error::UnexpectedReply)
    ));
    let folders = |host: &Host| host.list_directory("~".into(), false);
    assert_eq!(reply(&[root], folders)?.1?.names, ["src"]);
    assert!(matches!(
        reply(slice::from_ref(&complete), folders)?.1,
        Err(Error::UnexpectedReply)
    ));

    for bad in [
        json!([".."]),
        json!(["a/b"]),
        json!(["a", "a"]),
        json!(["a\nb"]),
    ] {
        complete["files"] = bad;
        assert!(matches!(
            reply(slice::from_ref(&complete), list)?.1,
            Err(Error::UnexpectedReply)
        ));
    }
    complete["files"] = json!((0..128).map(|i| format!("{i:03}")).collect::<Vec<_>>());
    assert!(matches!(
        reply(&[complete], list)?.1,
        Err(Error::ResponseLimit)
    ));
    Ok(())
}

#[test]
fn worktrees_use_the_bound_process_and_return_absolute_paths() -> Result<()> {
    let process = Address::decode(&[1; 48])?;
    let list = |host: &Host| host.worktrees(process);
    let (command, paths) = reply(&[json!(["/work", "/work bench"])], list)?;
    assert!(
        matches!(command, ApiRequest::Filesystem(FilesystemRequest::Worktrees { terminal: id }) if id == process)
    );
    assert_eq!(paths?, ["/work", "/work bench"]);
    assert!(matches!(
        reply(&[json!(["../work"])], list)?.1,
        Err(Error::UnexpectedReply)
    ));
    Ok(())
}

#[test]
fn preview_results_must_match_distinct_requested_files() -> Result<()> {
    let process = Address::decode(&[1; 48])?;
    let find = |host: &Host| {
        host.resolve_files(
            process,
            [("out.log", false), ("bad\npath", false), ("src", true)].into_iter(),
            || false,
        )
    };
    let (cmd, files) = reply(
        &[json!([1, "/repo/src"]), json!([0, "/repo/out.log"])],
        find,
    )?;
    assert!(
        matches!(cmd, ApiRequest::Filesystem(FilesystemRequest::Resolve {
        terminal: id, paths, pointed: Some(1),
    }) if id == process && paths == ["out.log","src"])
    );
    assert_eq!(
        files?,
        [Some("/repo/out.log".into()), None, Some("/repo/src".into())]
    );
    for invalid in [
        json!([0, "/other"]),
        json!([2, "/out"]),
        json!([1, "../src"]),
    ] {
        let (_, files) = reply(&[json!([0, "/first"]), invalid], find)?;
        assert!(matches!(files, Err(Error::UnexpectedReply)));
    }
    Ok(())
}

#[test]
fn file_lookups_keep_their_indices_across_batches_and_stop_when_canceled() -> Result<()> {
    let process = Address::decode(&[1; 48])?;
    let names = (0..130).map(|i| match i {
        129 => ("build.rs", true),
        128 => ("missing", false),
        _ => ("bad\npath", false),
    });
    let (command, files) = reply(&[json!([1, "/repo/build.rs"])], |host| {
        assert!(matches!(
            host.resolve_files(process, names.clone(), || true),
            Err(Error::Canceled(_))
        ));
        host.resolve_files(process, names, || false)
    })?;
    assert!(
        matches!(command, ApiRequest::Filesystem(FilesystemRequest::Resolve { paths, pointed: Some(1), .. })
        if paths == ["missing", "build.rs"])
    );
    let files = files?;
    assert_eq!(files.len(), 130);
    assert!(files[..129].iter().all(Option::is_none));
    assert_eq!(files[129].as_deref(), Some("/repo/build.rs"));
    Ok(())
}
