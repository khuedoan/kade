use crate::support;
pub(super) use crate::support::{HOST, Process, private_runtime, ready_host, wait_for};
use kade_client::api::{self, close_id};
use kade_client::terminal::Opening;
use kade_protocol::api::block::{LaunchOptions, PaneSplit, PaneTarget, TerminalBinding};
use kade_protocol::api::catalog::{
    Catalog, CatalogDecoder, CatalogVersion, CloseReceipt, PlacementReceipt, RestoreReceipt,
};
use kade_protocol::api::framing;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, WORKSPACE_CATALOG};
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, ClientRequest, SessionRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{CloseTarget, ClosedSession, ResolvedClose, UndoSelector};
use kade_protocol::api::window::{SplitAxis, WindowCloseGuard, WindowView};
use kade_protocol::terminal::{Address, AttachMode};
use kade_protocol::{BlockId, ClientId, ProcessRef, Rejection, RequestId, WindowId, frame};
use rustix::process::{self, Pid};
use serde::de::DeserializeOwned;
use std::ffi::{OsStr, OsString};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, fs};
use tempfile::TempDir;

impl Process {
    pub(super) fn crash(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }

    pub(super) fn stop(&mut self) {
        assert!(
            Command::new("kill")
                .args(["-TERM", &self.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );

        let status = self.wait("clean workspace shutdown");
        assert!(status.success());
    }
}

pub(super) fn search_path(directories: &[&Path]) -> OsString {
    let path = env::var_os("PATH").unwrap();
    env::join_paths(
        directories
            .iter()
            .map(|dir| dir.to_path_buf())
            .chain(env::split_paths(&path)),
    )
    .unwrap()
}

#[track_caller]
pub(super) fn write_executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

pub(super) fn cli(socket: &Path) -> Command {
    let home = socket.parent().expect("private runtime");
    let mut command = Command::new(HOST);
    command
        .env("KADE_SOCKET", socket)
        .env_remove("KADE_TERM")
        .env_remove("KADE_BLOCK")
        .env_remove("KADE_TERMINAL")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home)
        .current_dir(home);

    command
}

#[track_caller]
pub(super) fn json<T: DeserializeOwned>(socket: &Path, args: &[&str]) -> T {
    let text = run(socket, args);
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{args:?}: {error}: {text}"))
}

#[track_caller]
pub(super) fn run(socket: &Path, args: &[&str]) -> String {
    let output = cli(socket).args(args).output().expect("run kade");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8(output.stdout).expect("UTF-8 CLI output")
}

pub(super) struct Host {
    // Stop the host before deleting its files.
    process: Process,
    persist: bool,
    runtime: TempDir,
    pub(super) socket: PathBuf,
}

impl Host {
    pub(super) fn version(&self) -> CatalogVersion {
        observe(&self.socket)().0.version
    }

    pub(super) fn process(&self, name: &str) -> ProcessRef {
        process(&self.socket, name)
    }

    pub(super) fn name(&self, block: BlockId) -> String {
        observe(&self.socket)()
            .0
            .terminal(block)
            .unwrap()
            .name
            .clone()
    }

    pub(super) fn blocks<const N: usize>(&self, names: [&str; N]) -> [BlockId; N] {
        let (catalog, _) = observe(&self.socket)();
        names.map(|name| catalog.process(name).expect("terminal in catalog").block)
    }

    pub(super) fn new() -> Self {
        Self::start(private_runtime())
    }

    pub(super) fn start(runtime: TempDir) -> Self {
        Self::with_storage(runtime, false)
    }

    pub(super) fn persistent() -> Self {
        Self::with_storage(private_runtime(), true)
    }

    pub(super) fn with_storage(runtime: TempDir, persist: bool) -> Self {
        let (process, socket) = spawn_host(runtime.path(), persist);
        Self {
            process,
            persist,
            runtime,
            socket,
        }
    }

    pub(super) fn restart(mut self) -> Self {
        self.process.stop();
        Self::with_storage(self.runtime, self.persist)
    }

    pub(super) fn stop(mut self) {
        self.process.stop();
    }

    pub(super) fn root(&self) -> &Path {
        self.runtime.path()
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.root().join(name)
    }

    pub(super) fn command(&self) -> Command {
        cli(&self.socket)
    }

    #[track_caller]
    pub(super) fn json<T: DeserializeOwned>(&self, args: &[&str]) -> T {
        json(&self.socket, args)
    }

    #[track_caller]
    pub(super) fn undo(&self, args: &[&str]) -> WindowView {
        let receipt: RestoreReceipt = self.json(args);
        let [window] = receipt.windows.try_into().expect("one restored window");
        window
    }

    #[track_caller]
    pub(super) fn run(&self, args: &[&str]) -> String {
        run(&self.socket, args)
    }

    #[track_caller]
    pub(super) fn tab(&self, command: &ApiRequest) -> WindowView {
        workspace_request(&self.socket, command)
            .unwrap()
            .expect("expected one tab")
    }

    #[track_caller]
    pub(super) fn edit(&self, command: &ApiRequest) {
        let stream = send(&self.socket, command);
        read_records::<serde_json::Value>(stream).unwrap();
    }

    #[track_caller]
    pub(super) fn reject(&self, command: &ApiRequest) {
        workspace_request(&self.socket, command).unwrap_err();
    }

    pub(super) fn open(&self, op: u8, data: &[u8]) -> UnixStream {
        open_stream(&self.socket, op, data)
    }

    pub(super) fn attach(&self, mode: AttachMode, name: &str) -> UnixStream {
        attach_stream(&self.socket, mode, name)
    }

    pub(super) fn job(&self, script: &str, args: &[&str]) -> String {
        let mut command = vec![
            "run",
            "--",
            "/bin/sh",
            "-ec",
            script,
            "test",
            self.root().to_str().unwrap(),
        ];
        command.extend_from_slice(args);

        self.run(&command).trim().to_owned()
    }
}

pub(super) fn spawn_host(runtime: &Path, persist: bool) -> (Process, PathBuf) {
    let socket = runtime.join("tty.sock");
    let host = spawn_host_at(runtime, &socket, Path::new("/bin/sh"), persist);
    (host, socket)
}

pub(super) fn spawn_host_at(runtime: &Path, socket: &Path, shell: &Path, persist: bool) -> Process {
    spawn_host_with_path(runtime, socket, shell, persist, None)
}

pub(super) fn spawn_host_with_path(
    runtime: &Path,
    socket: &Path,
    shell: &Path,
    persist: bool,
    path: Option<&OsStr>,
) -> Process {
    let mut command = host_command(runtime, shell, persist);
    if let Some(path) = path {
        command.env("PATH", path);
    }

    ready_host(&mut command, socket)
}

pub(super) fn host_command(runtime: &Path, shell: &Path, persist: bool) -> Command {
    let mut command = Command::new(HOST);
    if persist {
        command.env_remove("KADE_RESUME");
    } else {
        command.env("KADE_RESUME", "0");
    }

    command
        .env_remove("KADE_SOCKET")
        .env_remove("KADE_TERM")
        .env("HOME", runtime)
        .env("XDG_STATE_HOME", runtime)
        .env("XDG_CONFIG_HOME", runtime.join("config"))
        .env("SHELL", shell)
        .env("ENV", "/dev/null")
        .env_remove("BASH_ENV")
        .env("ZDOTDIR", runtime)
        .current_dir(runtime);
    command
}

pub(super) fn connect(socket: &Path) -> UnixStream {
    let stream = UnixStream::connect(socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();

    stream
}

pub(super) fn attach_stream(socket: &Path, mode: AttachMode, name: &str) -> UnixStream {
    let mut stream = connect(socket);
    Opening::bind(&mut stream, Address::Lookup.open(mode, name)).unwrap();
    stream
}

pub(super) fn open_stream(socket: &Path, op: u8, data: &[u8]) -> UnixStream {
    let mut stream = connect(socket);
    frame::write_frame(&mut stream, op, data).unwrap();
    stream
}

pub(super) fn workspace_request(
    socket: &Path,
    command: &ApiRequest,
) -> Result<Option<WindowView>, String> {
    let mut tabs = workspace_tabs(socket, command)?;
    assert!(tabs.len() <= 1, "expected at most one tab, got {tabs:?}");
    Ok(tabs.pop())
}

pub(super) fn workspace_tabs(
    socket: &Path,
    command: &ApiRequest,
) -> Result<Vec<WindowView>, String> {
    let stream = send(socket, command);
    match command {
        ApiRequest::Window(WindowRequest::Launch { .. })
        | ApiRequest::Block(BlockRequest::Move { .. }) => {
            let receipts = read_records::<PlacementReceipt>(stream)?;
            assert_eq!(receipts.len(), 1);
            Ok(receipts
                .into_iter()
                .map(|receipt| {
                    receipt.validate().unwrap();
                    receipt.destination
                })
                .collect())
        }
        ApiRequest::Client(ClientRequest::UndoClose { .. }) => {
            let [receipt] = read_records::<RestoreReceipt>(stream)?
                .try_into()
                .expect("one Undo receipt");
            Ok(receipt.windows)
        }
        ApiRequest::Session(SessionRequest::Close { .. })
        | ApiRequest::Window(WindowRequest::Close { .. } | WindowRequest::CloseBlocks { .. }) => {
            read_close_receipt(stream)?;
            Ok(Vec::new())
        }
        _ => read_records(stream),
    }
}

pub(super) fn read_close_receipt(stream: UnixStream) -> Result<CloseReceipt, String> {
    let [receipt] = read_records(stream)?.try_into().expect("one close receipt");
    Ok(receipt)
}

pub(super) fn send(socket: &Path, command: &ApiRequest) -> UnixStream {
    let mut stream = UnixStream::connect(socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    framing::write_command(&mut stream, command).unwrap();
    stream
}

pub(super) fn resolve_undo(
    host: &Host,
    client: Option<ClientId>,
    selector: UndoSelector,
) -> Result<ApiRequest, String> {
    let stream = connect(&host.socket);
    let lookup = ApiRequest::Client(ClientRequest::ResolveUndo { client, selector });
    let target = api::request(&mut &stream, &mut &stream, &lookup)
        .and_then(api::Response::one::<ResolvedClose>)
        .map_err(|error| error.to_string())?;
    Ok(ApiRequest::Client(ClientRequest::UndoClose {
        client,
        target: CloseTarget::Resolved(target),
    }))
}

/// Start an interactive shell without a window and return its name.
pub(super) fn detached_shell(socket: &Path) -> String {
    let request = ApiRequest::Terminal(TerminalRequest::Run {
        request_id: RequestId::new(*uuid::Uuid::new_v4().as_bytes()).unwrap(),
        session: None,
        argv: None,
        cwd: None,
        wait: false,
        options: LaunchOptions::default(),
    });
    let (tag, reply) = frame::read_frame(&mut send(socket, &request)).unwrap();
    assert_eq!(tag, b'm');
    serde_json::from_slice::<TerminalBinding>(&reply)
        .unwrap()
        .name
}

/// Start a default shell in the target.
pub(super) fn launch(target: PaneTarget) -> ApiRequest {
    ApiRequest::Window(WindowRequest::Launch {
        request_id: RequestId::new(*uuid::Uuid::new_v4().as_bytes()).unwrap(),
        target,
        cwd: None,
        argv: None,
        options: LaunchOptions::default(),
    })
}

pub(super) fn close_tab(socket: &Path, id: WindowId) -> ApiRequest {
    ApiRequest::Window(WindowRequest::Close {
        guard: WindowCloseGuard::Selection,
        selection: vec![id],
        client: None,
        close: close_id(),
        at: observe(socket)().0.version,
    })
}

pub(super) fn new_tab(id: WindowId) -> ApiRequest {
    launch(PaneTarget::NewWindow {
        id,
        session: None,
        inherit_from: None,
    })
}

pub(super) fn stale_process() -> ProcessRef {
    Address::decode(&[255; 48]).unwrap()
}

pub(super) fn process(socket: &Path, name: &str) -> ProcessRef {
    observe(socket)()
        .0
        .process(name)
        .unwrap_or_else(|| panic!("No terminal named {name}"))
}

pub(super) fn split(id: WindowId, pane: &str, anchor: ProcessRef, axis: SplitAxis) -> ApiRequest {
    launch(PaneTarget::Split(PaneSplit {
        id,
        pane: pane.into(),
        anchor: anchor.into(),
        direction: axis.into(),
        percent: None,
        bounds: None,
    }))
}

pub(super) fn read_records<T: DeserializeOwned>(mut stream: UnixStream) -> Result<Vec<T>, String> {
    let mut records = Vec::new();
    loop {
        match frame::read_frame(&mut stream).unwrap() {
            (b't', record) => records.push(
                serde_json::from_slice(&frame::read_message(&mut stream, record).unwrap()).unwrap(),
            ),
            (b'x', bytes) => {
                assert!(bytes.is_empty(), "unexpected completion data");
                support::expect_eof(&mut stream);
                return Ok(records);
            }
            (b'e', error) => return Err(Rejection::decode(&error).unwrap().to_string()),
            frame => panic!("Unexpected workspace frame {frame:?}"),
        }
    }
}

pub(super) fn closed_sessions(host: &Host, client: Option<ClientId>) -> Vec<ClosedSession> {
    let stream = connect(&host.socket);
    let command = ApiRequest::Session(SessionRequest::Closed { client });
    api::request(&mut &stream, &mut &stream, &command)
        .unwrap()
        .records
        .into_iter()
        .map(|record| serde_json::from_value(record).unwrap())
        .collect()
}

pub(super) fn alive(pid: &str) -> bool {
    let pid = Pid::from_raw(pid.parse().unwrap()).unwrap();
    process::test_kill_process(pid).is_ok()
}

pub(super) fn observe(socket: &Path) -> impl FnMut() -> (Catalog, Vec<WindowView>) + use<> {
    let mut stream = open_stream(socket, CATALOG_SUBSCRIBE, WORKSPACE_CATALOG);
    let mut decoder = CatalogDecoder::default();

    move || loop {
        let (op, data) = frame::read_frame(&mut stream).unwrap();
        if let Some(snapshot) = decoder.receive(op, &data).unwrap() {
            return (snapshot.catalog, snapshot.windows);
        }
    }
}

pub(super) fn pane_names(socket: &Path) -> Vec<String> {
    observe(socket)()
        .0
        .terminals
        .into_iter()
        .map(|pane| pane.name)
        .collect()
}

pub(super) fn catalog_tab(socket: &Path, id: WindowId) -> Option<WindowView> {
    observe(socket)().1.into_iter().find(|tab| tab.id == id)
}
