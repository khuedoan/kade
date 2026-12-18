//! Process fixtures for the workspace and CLI.

use kade_client::api;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{COMMAND, PROBE};
use kade_protocol::terminal::Address;
use kade_protocol::{ProcessRef, frame};
use serde_json::{Value, json};
use std::fs::Permissions;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub(super) const HOST: &str = env!("CARGO_BIN_EXE_kade");

pub(super) struct Process(pub(super) Child);

impl Process {
    #[track_caller]
    pub(super) fn wait(&mut self, description: &str) -> ExitStatus {
        wait_for(description, || self.0.try_wait().unwrap())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Err(error) = self.0.kill() {
            eprintln!("Could not stop test process {}. {error}", self.0.id());
        }

        if let Err(error) = self.0.wait() {
            eprintln!("Could not reap test process {}. {error}", self.0.id());
        }
    }
}

#[track_caller]
pub(super) fn wait_for<T>(description: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);

    loop {
        if let Some(value) = check() {
            return value;
        }

        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn private_runtime() -> TempDir {
    use std::os::unix::fs::PermissionsExt as _;

    tempfile::Builder::new()
        .prefix("kade-host-test-")
        .permissions(Permissions::from_mode(0o700))
        // macOS reports working directories without the symbolic link in /tmp.
        .tempdir_in(Path::new("/tmp").canonicalize().unwrap())
        .unwrap()
}

pub(super) fn ready_host(command: &mut Command, socket: &Path) -> Process {
    let mut host = Process(
        command
            .args(["host", "--bare"])
            .env("KADE_SOCKET", socket)
            .spawn()
            .expect("start workspace"),
    );

    let stream = wait_for("workspace socket", || {
        assert!(host.0.try_wait().unwrap().is_none(), "workspace exited");
        UnixStream::connect(socket).ok()
    });

    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    api::probe(&mut &stream, &mut &stream).expect("workspace must answer after restore");

    host
}

pub(super) fn listen(path: &Path) -> UnixListener {
    let listener = UnixListener::bind(path).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

#[track_caller]
pub(super) fn expect_eof(stream: &mut UnixStream) {
    use std::io::{ErrorKind, Read as _};

    // A child can exit while another test waits for the connection to close.
    // read_exact retries an interrupted system call but still rejects any data.
    let end = stream.read_exact(&mut [0]).expect_err("unexpected data");
    assert_eq!(end.kind(), ErrorKind::UnexpectedEof);
}

pub(super) fn accept(listener: &UnixListener) -> UnixStream {
    let stream = wait_for("CLI connection", || {
        let (stream, _) = listener.accept().ok()?;
        // macOS streams inherit the nonblocking mode of the listener.
        stream.set_nonblocking(false).unwrap();
        Some(stream)
    });

    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
}

pub(super) fn accept_probe(listener: &UnixListener) -> UnixStream {
    let mut stream = accept(listener);
    assert_eq!(
        frame::read_frame(&mut stream).unwrap(),
        (PROBE, WORKSPACE_PROTOCOL.to_be_bytes().to_vec())
    );
    stream
}

pub(super) fn resolve_terminal(listener: &UnixListener, name: &str) -> ProcessRef {
    let mut stream = accept_probe(listener);
    let process = Address::decode(&[1; 48]).unwrap();
    let info = json!({
        "protocol": WORKSPACE_PROTOCOL, "epoch": process.boot, "host_build": {"version":"test"},
    });
    frame::write_frame(&mut stream, PROBE, &serde_json::to_vec(&info).unwrap()).unwrap();
    let (kind, bytes) = frame::read_frame(&mut stream).unwrap();
    assert_eq!(kind, COMMAND);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"op":"terminal.resolve","name":name})
    );
    let binding = json!({"name":name,"process":process});
    frame::write_frame(&mut stream, b'm', &serde_json::to_vec(&binding).unwrap()).unwrap();
    frame::write_frame(&mut stream, b'x', &[]).unwrap();
    expect_eof(&mut stream);
    process
}
