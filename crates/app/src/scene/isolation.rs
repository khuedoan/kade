//! Exercise the scene through normal desktop commands without any native services.

use super::{self as scene, Builtin, Driver, HostEvent, State};
use crate::actions::{Command, ConnectionEntry, HostAction, Page};
use crate::session::scene_process;
use gpui::{ClipboardItem, TestAppContext, VisualTestContext, px, size};
use kade_client::PaneId;

struct Window {
    cx: VisualTestContext,
    driver: Driver,
}

impl Window {
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(scene::prepare);
        let root = cx.open_window(size(px(1210.), px(748.)), scene::new);
        let driver = cx.update(|cx| root.read(cx).expect("open desktop").driver(cx));
        let mut window = Self {
            cx: VisualTestContext::from_window(root.into(), cx),
            driver,
        };
        window.ready();
        window
    }

    fn ready(&mut self) -> PaneId {
        let id = self.state().focus.expect("active pane");
        self.cx.update(|_, cx| {
            self.driver
                .apply(id, HostEvent::Ready, cx)
                .expect("pane attached");
        });
        self.cx.run_until_parked();
        id
    }

    fn state(&mut self) -> State {
        self.cx.update(|window, cx| self.driver.state(window, cx))
    }

    fn command(&mut self, action: Builtin) {
        self.cx
            .update(|window, cx| self.driver.command(action, window, cx));
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn pickers_need_no_host_profile_or_remote_connections(cx: &mut TestAppContext) {
    let mut window = Window::open(cx);

    for action in [
        Builtin::OpenCommandPalette,
        Builtin::SwitchSession,
        Builtin::RemoteHosts,
        Builtin::ForgetSavedHost,
    ] {
        window.command(action);
        window.cx.update(|_, cx| {
            let app = window.driver.desktop.read(cx);
            let picker = app.overlay.palette.as_ref().expect("open picker");
            assert!(picker.load.is_none());
            assert!(picker.notice.is_none());
            match (&picker.page, action) {
                (Page::Commands(search), Builtin::OpenCommandPalette) => {
                    assert!(search.hosts.is_empty());
                }
                (Page::Sessions(search), Builtin::SwitchSession) => {
                    assert!(search.remote.is_empty());
                    assert_eq!(
                        app.workspace.catalog().live_sessions().unwrap()[0].name,
                        "Development"
                    );
                }
                (Page::Hosts(HostAction::Open, hosts), Builtin::RemoteHosts)
                | (Page::Hosts(HostAction::Forget, hosts), Builtin::ForgetSavedHost) => {
                    assert!(hosts.is_empty());
                }
                _ => panic!("wrong picker for {action:?}"),
            }
        });
    }
}

#[gpui::test]
fn adding_a_machine_keeps_invites_out_of_ssh(cx: &mut TestAppContext) {
    let mut window = Window::open(cx);
    window.command(Builtin::ConnectToHost);
    for (keys, ssh) in [("a tab", true), ("b shift-tab", false)] {
        window.cx.simulate_keystrokes(keys);
        window.cx.update(|_, cx| {
            let app = window.driver.desktop.read(cx);
            let picker = app.overlay.palette.as_ref().expect("pairing field");
            assert!(matches!(
                (&picker.page, ssh),
                (Page::Connect(ConnectionEntry::Ssh), true)
                    | (Page::Connect(ConnectionEntry::Invite), false)
            ));
            assert!(picker.query.is_empty());
            assert!(!picker.busy());
        });
    }
    window.cx.simulate_keystrokes("escape");
}

#[gpui::test]
fn a_scene_does_not_offer_operations_that_need_a_native_host(cx: &mut TestAppContext) {
    let mut workspace = Window::open(cx);

    workspace.cx.update(|window, cx| {
        let desktop = workspace.driver.desktop.read(cx);
        assert!(!desktop.workspace.saves_checkpoints());
        assert!(desktop.can_run(&Command::Action(Builtin::OpenCommandPalette), window));
        assert!(desktop.can_run(&Command::Action(Builtin::ClosePane), window));

        for action in [
            Builtin::UseCurrentHostAsHome,
            Builtin::ShareCurrentHost,
            Builtin::GoToDirectory,
            Builtin::InsertFile,
            Builtin::QuickPreview,
            Builtin::PreviewFile,
        ] {
            assert!(!desktop.can_run(&action.into(), window), "{action:?}");
        }
        assert!(!desktop.can_run(&Command::SubmitHostAddress, window));
    });
}

#[gpui::test]
fn activating_a_scene_preserves_its_motion_preference(cx: &mut TestAppContext) {
    let mut window = Window::open(cx);

    for reduced in [true, false] {
        window.cx.deactivate_window();
        window.cx.update(|w, cx| {
            assert!(!w.is_window_active());
            cx.set_reduce_motion(reduced);
            w.activate_window();
        });
        window.cx.run_until_parked();

        window.cx.update(|w, cx| {
            assert!(w.is_window_active());
            assert_eq!(cx.reduce_motion(), reduced);
        });
    }
}

#[gpui::test]
fn the_terminal_and_find_share_a_private_clipboard(cx: &mut TestAppContext) {
    let mut window = Window::open(cx);
    window.cx.update(|_, cx| {
        cx.write_clipboard(
            gpui::ClipboardKind::Standard,
            ClipboardItem::new_string("outside".into()),
        );
    });

    window.command(Builtin::CopyBlockId);
    window.command(Builtin::FindTerminalText);
    window.cx.simulate_keystrokes("ctrl-v");

    assert_eq!(
        window.state().find,
        Some(scene_process("main").block.to_string())
    );
    window.cx.update(|_, cx| {
        let platform = cx.read_clipboard(gpui::ClipboardKind::Standard).unwrap();
        assert_eq!(platform.text().as_deref(), Some("outside"));
    });
}
