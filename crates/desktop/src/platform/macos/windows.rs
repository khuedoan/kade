use super::{Activate, Quit, reopen, set_menus};
use crate::actions::shortcuts::Shortcuts;
use crate::connection::Host;
use crate::hosts::{self, HostDeck, RemoteConnections, WindowSpec};
use crate::scene;
use gpui::{App, OwnedMenuItem, TestAppContext, VisualTestContext, WindowHandle, px, size};
use kade_client::connection::{Access, ClientPool};
use std::cell::Cell;
use std::process::Command;
use std::rc::Rc;
use std::{env, io};

type Workspace = WindowHandle<HostDeck>;

fn local() -> Host {
    Host::local(
        kade_paths::workspace_dir().expect("private socket directory"),
        || Err(io::Error::other("Fixture offline")),
    )
}

fn open(cx: &mut TestAppContext, requests: Vec<WindowSpec>) -> Workspace {
    let task = cx.update(|cx| HostDeck::open_windows(cx, requests));
    let root = cx
        .foreground_executor()
        .block_test(task)
        .expect("open workspaces");
    root.update(cx, |_, w, _| w.activate_window())
        .expect("focus workspace");
    cx.run_until_parked();
    root
}

fn close(window: Workspace, cx: &mut TestAppContext) {
    VisualTestContext::from_window(window.into(), cx).deactivate_window();
    window
        .update(cx, |_, w, _| w.remove_window())
        .expect("close workspace");
    cx.run_until_parked();
}

fn windows(cx: &TestAppContext) -> Vec<Workspace> {
    cx.read(|cx| {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<HostDeck>())
            .collect()
    })
}

fn saved() -> Vec<WindowSpec> {
    let mut requests =
        hosts::initial_windows(Vec::new(), &ClientPool::default(), &Access::unrestricted())
            .expect("read saved windows")
            .windows;
    for request in &mut requests {
        assert_eq!(request.machines.len(), 1, "one saved host per window");
        assert!(request.machines[0].0.is_this_computer(), "restore this Mac");
        request.machines[0].0 = local();
    }
    requests
}

fn choose(label: &str, cx: &mut App) {
    let menu = cx
        .get_menus()
        .expect("application menus")
        .into_iter()
        .flat_map(|m| m.items)
        .find_map(|item| match item {
            OwnedMenuItem::Action { name, action, .. } if name == label => Some(action),
            _ => None,
        })
        .expect("a registered menu action");
    assert!(
        cx.is_action_available(menu.as_ref()),
        "{label} must be enabled"
    );
    cx.dispatch_action(menu.as_ref());
}

fn restore_group(cx: &mut TestAppContext) {
    let root = open(cx, vec![WindowSpec::new(vec![(local(), None)])]);
    let expected = size(px(918.), px(561.));
    cx.simulate_window_resize(root.into(), expected);
    cx.simulate_keystrokes(root.into(), "cmd-shift-n");
    cx.run_until_parked();
    let both = windows(cx);
    assert_eq!(both.len(), 2, "one new window for the shortcut");
    let other = both
        .into_iter()
        .find(|w| *w != root)
        .expect("a distinct window");
    other
        .update(cx, |_, w, _| w.toggle_fullscreen())
        .expect("enter full screen");
    cx.simulate_window_resize(other.into(), size(px(831.), px(517.)));
    cx.run_until_parked();
    let snapshot = saved();
    assert_eq!(snapshot.len(), 2, "save both open windows");
    close(other, cx);
    assert_eq!(saved().len(), 1, "remove only the closed window");
    close(root, cx);

    open(cx, snapshot);
    let mut restored = Vec::new();
    for window in windows(cx) {
        let frame = window
            .update(cx, |_, w, _| (w.is_fullscreen(), w.bounds().size))
            .expect("read restored frame");
        restored.push(frame);
        close(window, cx);
    }
    restored.sort_by_key(|(full, _)| *full);
    assert_eq!(
        restored,
        [(false, expected), (true, size(px(831.), px(517.)))],
        "retain both frames and modes"
    );
}

fn reopen_and_quit(cx: &mut TestAppContext) {
    assert_eq!(windows(cx).len(), 0, "all closed");
    cx.update(|cx| {
        reopen(cx);
        reopen(cx);
    });
    cx.run_until_parked();
    assert_eq!(windows(cx).len(), 1, "one Dock reopen in flight");
    cx.update(reopen);
    cx.run_until_parked();
    assert_eq!(windows(cx).len(), 1, "reopen selects the existing window");
    cx.update(|cx| choose("New Window", cx));
    cx.run_until_parked();
    assert_eq!(windows(cx).len(), 2, "the File menu adds a workspace");
    for window in windows(cx) {
        close(window, cx);
    }
    let count = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let count = Rc::clone(&count);
        cx.on_action(move |_: &Quit, _| count.set(count.get() + 1));
        choose("Quit Kade", cx);
        choose("New Window", cx);
    });
    cx.run_until_parked();
    assert_eq!(count.get(), 1, "Quit works with no windows");
    assert_eq!(windows(cx).len(), 1, "New Window works with no windows");
}

#[gpui::test]
fn workspace_windows(cx: &mut TestAppContext) {
    const CHILD: &str = "KADE_TEST_WINDOWS_HOME";
    let Some(home) = env::var_os(CHILD) else {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let home = directory.path().canonicalize().unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::macos::windows::workspace_windows",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, &home)
            .env("HOME", &home)
            .env("CFFIXED_USER_HOME", &home)
            .env("TMPDIR", &home)
            .env("XDG_DATA_HOME", home.join("data"))
            .current_dir(&home)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(home.join("data/kade/hosts/open-hosts.json").is_file());
        return;
    };
    assert_eq!(env::current_dir().unwrap().as_os_str(), home);
    cx.executor().allow_parking();
    cx.update(|cx| {
        scene::prepare(cx);
        cx.set_global(RemoteConnections::new(
            ClientPool::default(),
            Access::unrestricted(),
            Some(kade_paths::hosts().unwrap()),
            cx,
        ));
        set_menus(cx, &Shortcuts::default());
        cx.on_action(Activate::run);
    });
    restore_group(cx);
    reopen_and_quit(cx);
}
