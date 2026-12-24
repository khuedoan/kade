use super::{click, draw, open};
use crate::scene::{self, Workspace};
use crate::session::{NEXT_BOOT, TEST_BOOT, catalog};
use crate::window::Desktop;
use crate::workspace::View;
use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle, px, size};
use kade_client::host::Host;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{ACTIVITY_CATALOG, CATALOG_SUBSCRIBE, COMMAND, PROBE};
use kade_protocol::{BootId, frame};
use serde_json::json;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

struct Peer {
    dir: TempDir,
    catalogs: async_channel::Receiver<UnixStream>,
    boot: Arc<Mutex<BootId>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Peer {
    fn new(operation: &'static str) -> Self {
        let dir = tempfile::tempdir().expect("temporary directory");
        let listener =
            UnixListener::bind(dir.path().join("tty.sock")).expect("bind fixture socket");
        let (sender, catalogs) = async_channel::bounded(1);
        let boot = Arc::new(Mutex::new(TEST_BOOT));
        let current = Arc::clone(&boot);
        let worker = thread::spawn(move || {
            for socket in listener.incoming() {
                if sender.is_closed() {
                    return;
                }

                let mut socket = socket.expect("accepted socket");
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .expect("set test read timeout");
                let (tag, payload) = frame::read_frame(&mut socket).expect("workspace frame");
                let epoch = *current.lock().expect("fixture boot");
                match tag {
                    CATALOG_SUBSCRIBE if payload == ACTIVITY_CATALOG => {}
                    CATALOG_SUBSCRIBE => {
                        let catalog = catalog(epoch, 0, &json!([]));
                        frame::write_frame(
                            &mut socket,
                            b'm',
                            &serde_json::to_vec(&catalog).expect("encode catalog"),
                        )
                        .expect("send catalog");
                        if sender.send_blocking(socket).is_err() {
                            return;
                        }
                    }
                    PROBE => {
                        assert_eq!(
                            payload,
                            WORKSPACE_PROTOCOL.to_be_bytes(),
                            "Use the current workspace protocol"
                        );
                        let info = json!({
                            "protocol": WORKSPACE_PROTOCOL, "epoch": epoch,
                            "host_name": "private-host-name", "host_build": {"version": "test"}
                        });
                        frame::write_frame(
                            &mut socket,
                            PROBE,
                            &serde_json::to_vec(&info).expect("encode discovery reply"),
                        )
                        .expect("send discovery reply");
                        let (tag, command) =
                            frame::read_frame(&mut socket).expect("request log command");
                        assert_eq!(tag, COMMAND, "Send the operation after discovery");
                        assert_eq!(
                            serde_json::from_slice::<serde_json::Value>(&command)
                                .expect("decode request log command"),
                            json!({"op":"server.logs"}),
                            "Fetch the existing host log"
                        );

                        for (seconds, operation, success) in [
                            (2, "server.status", true),
                            (3, operation, false),
                            (4, "/private/host/path", false),
                        ] {
                            let record = json!({
                                "unix_seconds": seconds, "operation": operation, "success": success,
                                "extra": "private-request-argument"
                            });
                            frame::write_frame(
                                &mut socket,
                                b'm',
                                &serde_json::to_vec(&record).expect("encode request row"),
                            )
                            .expect("send request row");
                        }
                        frame::write_frame(&mut socket, b'x', &[]).expect("finish reply");
                    }
                    _ => panic!("unexpected command tag {tag}"),
                }
            }
        });
        Self {
            dir,
            catalogs,
            boot,
            worker: Some(worker),
        }
    }

    fn catalog(&self, cx: &TestAppContext) -> UnixStream {
        cx.foreground_executor()
            .block_test(self.catalogs.recv())
            .expect("fixture catalog stream")
    }

    fn host(&self) -> Host {
        Host::directory(self.dir.path()).expect("fixture workspace")
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.catalogs.close();
        let _wake = UnixStream::connect(self.dir.path().join("tty.sock"));
        let result = self.worker.take().expect("fixture worker").join();
        if !thread::panicking() {
            result.expect("fixture worker result");
        }
    }
}

fn wait_link(cx: &mut TestAppContext, app: &Entity<Desktop>, connected: bool) {
    cx.foreground_executor()
        .clone()
        .block_test(cx.condition(app, |app, _| {
            app.workspace.catalog().connected() == connected
        }));
}

fn copy(view: &mut VisualTestContext) -> String {
    click(view, "diagnostics-copy");
    view.update(|_, cx| {
        cx.read_from_clipboard()
            .expect("clipboard item")
            .text()
            .expect("text clipboard")
    })
}

fn text(view: &mut VisualTestContext) -> String {
    draw(view);
    view.update(|w, _| {
        w.debug_a11y_tree_json()
            .expect("diagnostics accessibility tree")
    })
}

fn inspect_requests(report: &mut VisualTestContext) -> String {
    click(report, "diagnostics-requests");
    report.run_until_parked();
    let controls = text(report);
    for label in ["Summary", "Requests", "Network", "Failures only", "Refresh"] {
        assert!(controls.contains(label), "Missing {label} at narrow width");
    }

    let all = copy(report);
    assert!(all.contains("window.launch\tFailed"), "{all}");
    assert!(all.contains("server.status\tSucceeded"), "{all}");
    assert!(all.contains("Unknown operation\tFailed"), "{all}");
    assert!(
        all.find("window.launch").expect("failed operation")
            < all.find("server.status").expect("successful operation"),
        "{all}"
    );
    assert!(!all.contains("private"), "{all}");

    click(report, "diagnostics-failures");
    let failed = copy(report);
    assert!(failed.contains("window.launch\tFailed"), "{failed}");
    assert!(!failed.contains("server.status"), "{failed}");

    failed
}

#[gpui::test]
fn diagnostics_inspects_real_requests_and_catalog_connections(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(scene::prepare);
    let peer = Peer::new("window.launch");
    let second = Peer::new("window.close");
    let views = [
        (peer.host(), Some("Fixture A".into()), View::Window),
        (second.host(), Some("Fixture B".into()), View::Window),
    ];
    let root: WindowHandle<Workspace> = cx.open_window(size(px(1000.), px(700.)), |w, cx| {
        Workspace::with_views(views, None, w, cx)
    });
    let app = cx.update(|cx| root.read(cx).expect("workspace window").active(cx));
    wait_link(cx, &app, true);
    let catalog = peer.catalog(cx);

    let mut source = VisualTestContext::from_window(root.into(), cx);
    open(&mut source);
    let handle = cx.update(|cx| app.read(cx).diagnostics.window.expect("diagnostics window"));
    let mut report = VisualTestContext::from_window(handle.into(), cx);
    report.simulate_accessibility_activation();
    report.simulate_resize(size(px(300.), px(320.)));

    click(&mut report, "diagnostics-network");
    let initial = copy(&mut report);
    assert!(initial.contains("Connecting"), "{initial}");
    assert!(initial.contains("Connected\tLocal socket"), "{initial}");

    let failed = inspect_requests(&mut report);

    source.simulate_keystrokes(scene::PALETTE_KEY);
    source.simulate_keystrokes("n e x t space h o s t enter");
    let other = cx.update(|cx| root.read(cx).expect("workspace window").active(cx));
    assert_ne!(
        other.entity_id(),
        app.entity_id(),
        "Next host should select the second host"
    );
    wait_link(cx, &other, true);
    let _other_catalog = second.catalog(cx);
    open(&mut source);
    let second_handle = cx.update(|cx| {
        other
            .read(cx)
            .diagnostics
            .window
            .expect("second diagnostics window")
    });
    let mut second_report = VisualTestContext::from_window(second_handle.into(), cx);
    click(&mut second_report, "diagnostics-requests");
    second_report.run_until_parked();
    let other_rows = copy(&mut second_report);
    assert!(other_rows.contains("window.close\tFailed"), "{other_rows}");
    assert!(!other_rows.contains("window.launch"), "{other_rows}");
    assert_eq!(
        copy(&mut report),
        failed,
        "The first report stays with its host"
    );

    *peer.boot.lock().expect("fixture boot") = NEXT_BOOT;
    drop(catalog);
    wait_link(cx, &app, false);
    let offline = text(&mut report);
    assert!(
        offline.contains("Connect to the workspace to read its request log."),
        "{offline}"
    );
    assert!(!offline.contains("window.launch"), "{offline}");

    wait_link(cx, &app, true);
    let _reconnected = peer.catalog(cx);
    click(&mut report, "diagnostics-network");
    let network = copy(&mut report);
    assert!(
        network.contains("Connected after host restart"),
        "{network}"
    );
    assert!(network.contains("Disconnected"), "{network}");
    assert!(!network.contains("private"), "{network}");
    assert_eq!(
        copy(&mut second_report),
        other_rows,
        "The second log stays online"
    );

    click(&mut report, "diagnostics-requests");
    report.run_until_parked();
    click(&mut report, "diagnostics-refresh");
    report.run_until_parked();
    assert_eq!(
        copy(&mut report),
        failed,
        "Refresh reads the reconnected host"
    );

    source.update(|w, _| w.remove_window());
    source.run_until_parked();
    assert!(
        cx.update(|cx| handle.read(cx).is_err() && second_handle.read(cx).is_err()),
        "Both reports should close when their source window closes"
    );
}
