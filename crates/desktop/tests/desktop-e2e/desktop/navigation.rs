use super::Rig;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::WindowId;
use kade_protocol::api::framing::{CATALOG_SUBSCRIBE, PUBLISHED_PEER, WORKSPACE_CATALOG};
use kade_protocol::api::window::WindowView;
use kade_transport::iroh::address;
use nix::unistd::Pid;
use std::collections::BTreeSet;
use std::fs;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_new_tab_after_upgrade() -> Result<()> {
    let rig = Rig::try_new()?;
    let executable = rig.path("kade-desktop");
    let server = rig.path("kade");
    fs::copy(fixture::bin("kade-desktop")?, &executable)?;
    fs::copy(fixture::bin("kade")?, &server)?;

    let (_app, _) = rig.open_binary(&executable, &["--local"])?;
    let first = rig.shell_pid("original shell")?;

    fs::remove_file(executable)?;
    fs::remove_file(server)?;
    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("shell after the executable was replaced")?;
    ensure!(second != first);

    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(first, "original shell after upgrade")?;

    Ok(())
}

fn members(rig: &Rig, session: &str) -> Result<BTreeSet<WindowId>> {
    Ok(rig
        .session_tabs(session)?
        .into_iter()
        .map(|tab| tab.id)
        .collect())
}

fn open_hosted_float(rig: &Rig, window: u64) -> Result<Pid> {
    let initial = rig.shell_pid("initial shell")?;
    rig.pick_result(window, "alt+p", "New tab")?;
    let docked = rig.pane_shell("docked shell")?;
    assert_ne!(docked.pid, initial);

    fixture::until("the host owns the new tab", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .any(|tab| tab.layout.blocks == [docked.block]))
    })?;

    rig.pick_result(window, "alt+p", "New floating terminal")?;
    Ok(docked.pid)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_find_stops_when_another_client_minimizes_the_pane() -> Result<()> {
    use kade_client::api;
    use kade_protocol::api::request::{ApiRequest, WindowRequest};
    use kade_protocol::api::window::FloatingEdit;
    use std::os::unix::net::UnixStream;

    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let docked = open_hosted_float(&rig, window)?;
    let floating = rig.shell_pid("floating shell")?;
    assert_ne!(floating, docked);

    rig.cmd(r"printf '\033[48;2;32;160;96m    lantern    \033[0m\n'")?;
    let visible = || rig.has_color(window, [32, 160, 96], 8);
    fixture::until("the floating shell is visible", visible)?;

    rig.display.keys(&["ctrl+shift+f"])?;
    rig.display.type_text("lantern", 8)?;
    rig.display.keys(&["ctrl+a", "ctrl+c"])?;
    rig.display.expect_clipboard("lantern")?;

    let tab = rig
        .host_tabs()?
        .into_iter()
        .find(|entry| !entry.layout.floating.is_empty())
        .context("Missing hosted floating group")?;
    let edit = ApiRequest::Window(WindowRequest::Layer {
        id: tab.id,
        edit: FloatingEdit::MinimizeAll,
    });

    let client = UnixStream::connect(rig.endpoint())?;
    client.set_read_timeout(Some(WAIT))?;
    api::probe(&mut &client, &mut &client)?;
    let reply = api::request(&mut &client, &mut &client, &edit)?;
    ensure!(reply.code == 0, "Host rejected the minimize request");
    fixture::until("the floating group is hidden", || Ok(!visible()?))?;

    rig.expect_shell(docked, "input after remote minimize")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_shared_floating_split() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let docked = open_hosted_float(&rig, window)?;
    let overlay = rig.fitted_shell("overlay")?;
    ensure!(overlay.pid != docked);

    rig.palette("Split pane right")?;
    let split = rig.fitted_shell("split")?;
    assert_ne!(split.pid, overlay.pid);
    assert_ne!(split.pid, docked);
    ensure!(
        split.size.columns < overlay.size.columns,
        "Split {split:?} did not shrink from {overlay:?}"
    );

    let check_groups = |expected: &[bool]| {
        fixture::until("another client sees each floating group", || {
            Ok(rig.host_tabs()?.iter().any(|entry| {
                let groups = &entry.layout.floating;
                groups
                    .iter()
                    .map(|group| group.minimized)
                    .eq(expected.iter().copied())
                    && groups.iter().any(|group| group.splits.len() == 1)
            }))
        })
    };
    check_groups(&[false])?;

    let under = rig.path("under");
    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.palette("Minimize floating pane")?;
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&under)))?;
        ensure!(!under.exists());
        Ok(())
    })?;

    assert_eq!(
        fixture::nonempty(&under, "underlying shell")?,
        format!("{docked}\n")
    );
    check_groups(&[true])?;

    rig.palette("Restore floating pane")?;
    check_groups(&[false])?;
    let restored = rig.shell_geometry("restored")?;
    ensure!(restored.pid == overlay.pid && restored.size.columns < overlay.size.columns);

    rig.palette("New floating terminal")?;
    let other = rig.shell_pid("another floating terminal")?;
    ensure!(other != docked && other != overlay.pid && other != split.pid);
    check_groups(&[false, false])?;

    rig.palette("Minimize all floating panes")?;
    check_groups(&[true, true])?;
    rig.expect_shell(docked, "input returns to the dock")?;

    rig.palette("Restore floating pane")?;
    check_groups(&[true, false])?;
    rig.expect_shell(other, "the front group returns first")?;

    rig.palette("Restore floating pane")?;
    check_groups(&[false, false])?;
    rig.expect_shell(overlay.pid, "the split group returns")
}

fn unavailable(rig: &Rig, window: u64, actions: &[&str]) -> Result<()> {
    for action in actions {
        rig.display.keys(&["alt+p"])?;
        fixture::until("the command palette shows a selection", || {
            rig.picker_has_selection(window, 70)
        })?;

        rig.display.type_text(action, 4)?;
        fixture::until(&format!("the palette hides {action}"), || {
            Ok(!rig.picker_has_selection(window, 70)?)
        })?;
        rig.display.keys(&["Escape"])?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_hosted_floats_stay_hosted_during_a_disconnect() -> Result<()> {
    use std::net::UdpSocket;

    let rig = Rig::with_host()?;
    let port = UdpSocket::bind("127.0.0.1:0")?
        .local_addr()?
        .port()
        .to_string();
    let serve = || rig.publish(&["--port", &port]);
    let (mut publisher, ticket) = serve()?;

    let args = ["--iroh", ticket.trim()];
    let (mut app, window) = rig.open(&args)?;
    let docked = open_hosted_float(&rig, window)?;
    let overlay = rig.shell_pid("floating terminal")?;
    ensure!(overlay != docked);
    fixture::until("host owns the floating group", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .any(|entry| entry.layout.floating.len() == 1))
    })?;

    rig.display.keys(&["alt+p"])?;
    rig.display.type_text("Minimize floating pane", 5)?;
    fixture::until("the shared pane can be minimized", || {
        rig.picker_has_selection(window, 70)
    })?;

    publisher.stop()?;
    fixture::until("offline shared panes reject local edits", || {
        Ok(!rig.picker_has_selection(window, 70)?)
    })?;

    let edits = [
        "Split pane right",
        "New terminal",
        "Rename tab",
        "Move pane to tab",
        "Balance splits",
        "Move pane to new tab",
        "New tab",
    ];
    rig.display.keys(&["Escape"])?;
    unavailable(&rig, window, &edits)?;

    rig.display.keys(&["alt+p"])?;
    rig.display.type_text("Minimize floating pane", 5)?;
    fixture::until(
        "the minimize command is unavailable before reconnect",
        || Ok(!rig.picker_has_selection(window, 70)?),
    )?;

    let (mut publisher, _) = serve()?;
    fixture::until("a new catalog enables the same command", || {
        rig.picker_has_selection(window, 70)
    })?;

    rig.display.keys(&["Return"])?;
    fixture::until("host applies the edit after the reconnect", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .any(|entry| entry.layout.floating.iter().any(|group| group.minimized)))
    })?;
    rig.expect_shell(docked, "docked shell after reconnect")?;

    rig.palette("Restore floating pane")?;
    rig.expect_shell(overlay, "restored floating terminal")?;

    rig.display.keys(&["alt+F4"])?;
    app.exited_cleanly()?;
    publisher.stop()?;

    let (_app, window) = rig.open(&args)?;
    unavailable(&rig, window, &edits)?;
    rig.display.keys(&["alt+p"])?;
    fixture::until("the restored client opens the palette offline", || {
        rig.picker_has_selection(window, 70)
    })?;

    rig.display.type_text("Minimize floating pane", 5)?;
    fixture::until("a saved hosted tab waits for its first catalog", || {
        Ok(!rig.picker_has_selection(window, 70)?)
    })?;

    let (_publisher, _) = serve()?;
    fixture::until("the restored client can edit the group again", || {
        rig.picker_has_selection(window, 70)
    })?;
    rig.display.keys(&["Escape"])?;
    rig.expect_shell(overlay, "same floating terminal after restart")?;

    Ok(())
}

pub(super) fn other_window(rig: &Rig, parent: u64, pid: u32) -> Result<u64> {
    let window = fixture::wait("secondary hosted tab window", WAIT, || {
        Ok(rig
            .display
            .windows()?
            .into_iter()
            .find(|window| window.id != parent))
    })?;
    ensure!(
        window.pid == Some(pid),
        "The tab window started a new process"
    );

    Ok(window.id)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_two_windows_share_tab_marks_and_route_focus_to_the_front() -> Result<()> {
    let rig = Rig::with_host()?;
    let (app, first) = rig.open_host()?;
    let main = rig.shell_pid("the first window opens the main tab")?;
    rig.palette("Open tab in new window")?;
    let second = other_window(&rig, first, app.0.id())?;
    rig.display.focus(second)?;
    rig.expect_shell(main, "the second window shares the main tab")?;
    rig.palette("Mute tab")?;
    rig.palette("Mark tab unread")?;
    fixture::until("the second window saves both marks", || {
        rig.saved_view(|view| view.tab_flags().eq([(true, true)]))
    })?;
    rig.display.focus(first)?;
    rig.palette("Unmute tab")?;
    fixture::until("the first window clears only the shared mute", || {
        rig.saved_view(|view| view.tab_flags().eq([(false, true)]))
    })?;

    rig.display.focus(second)?;
    rig.display.keys(&["alt+t"])?;
    rig.wait_for_tabs(2)?;
    let other = rig.shell_pid("the second window creates another tab")?;
    assert_ne!(main, other);
    let tabs = rig.host_tabs()?;
    let focus = |tab: &WindowView, expected| -> Result<()> {
        rig.cli(&["window", "focus", &tab.id.to_string()])?;
        fixture::until("the front window follows the host", || {
            rig.saved_view(|view| view.active_tab() == Some(tab.id))
        })?;
        rig.expect_shell(expected, "shell after host focus")
    };
    focus(&tabs[0], main)?;
    rig.display.focus(first)?;
    focus(&tabs[1], other)?;
    rig.display.focus(second)?;
    rig.expect_shell(main, "a background window keeps its tab")?;
    rig.display.keys(&["alt+F4"])?;
    fixture::until("the second window closes", || {
        Ok(rig
            .display
            .windows()?
            .iter()
            .all(|window| window.id != second))
    })?;
    rig.display.focus(first)?;
    rig.expect_shell(other, "the first window keeps its own selection")?;
    rig.palette("Mute tab")?;
    fixture::until("the remaining window saves changes", || {
        rig.saved_view(|view| view.tab_flags().eq([(false, false), (true, false)]))
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_drag_unopened_hosted_tab_out_of_the_sidebar() -> Result<()> {
    let rig = Rig::with_host()?;
    let (app, primary) = rig.open_host()?;
    let display = &rig.display;
    display.resize(primary, 900, 640)?;
    let original = rig.pane_shell("primary shell before drag")?;

    let tab: WindowView = serde_json::from_str(&rig.cli(&["window", "new", "--no-session"])?)?;
    let name = rig.terminal_name(tab.layout.blocks[0])?;
    let separate = rig
        .terminals()?
        .into_iter()
        .find(|tty| tty.name == name)
        .context("hosted shell")?;
    assert_eq!(separate.attachments, 0, "target is not open");

    let drag = || -> Result<()> {
        let [_, y] = fixture::wait("two hosted sidebar rows", WAIT, || {
            rig.sidebar_tabs::<2>(primary, 0)
        })?;
        display.move_pointer(primary, 80, y)?;
        display.press()?;
        display.move_pointer(primary, 110, y)?;
        display.move_pointer(primary, 400, y)?;
        display.move_pointer(primary, 960, y)
    };

    drag()?;
    display.keys(&["Escape"])?;
    display.release()?;
    rig.expect_shell(
        original.pid,
        "cancelled drag leaves focus in the main shell",
    )?;
    assert_eq!(
        display.windows()?.len(),
        1,
        "Escape cancels the outside drop"
    );
    assert_eq!(
        rig.viewers()?.get(&separate.pid),
        Some(&0),
        "the second tab stays unopened"
    );

    drag()?;
    display.release()?;
    display.focus(other_window(&rig, primary, app.0.id())?)?;
    let opened = rig.tab_shell(&tab)?;
    assert_eq!(opened.pid, separate.pid, "the original hosted shell");

    display.focus(primary)?;
    assert_eq!(
        rig.pane_shell("unchanged primary window")?,
        original,
        "primary still shows its original tab"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_hosted_tab_window() -> Result<()> {
    let rig = Rig::with_host()?;
    let dir = rig.session_dir();
    let config = rig.path("config/kade/config.lua");
    fs::create_dir_all(config.parent().unwrap())?;
    fs::write(
        &config,
        format!(
            "return {{workspace={{client_control={{['socket:{}/tty.sock']='desk'}}}}}}",
            dir.canonicalize()?.display()
        ),
    )?;

    let (app, primary) = rig.open(&[
        "--host-dir",
        dir.to_str().context("Invalid host path")?,
        "--local",
    ])?;
    rig.shell_pid("initial host shell")?;
    fixture::until("host registers the first window", || {
        Ok(rig.cli(&["client", "list"])?.contains("desk"))
    })?;

    rig.display.keys(&["alt+t"])?;
    let original = rig.pane_shell("original hosted tab")?;

    let open_window = |parent| -> Result<u64> {
        rig.palette("Open tab in new window")?;
        other_window(&rig, parent, app.0.id())
    };

    let proxy = super::connection::Proxy::replace(rig.endpoint())?;
    let secondary = open_window(primary)?;
    proxy.forward_viewer()?;
    rig.display.focus(secondary)?;
    assert_eq!(rig.pane_shell("tab in the second window")?, original);
    rig.palette("Find activity")?;
    rig.display.keys(&["Escape"])?;
    proxy.expect_idle()?;

    rig.display.focus(primary)?;
    rig.palette("Next host")?;
    assert_ne!(rig.pane_shell("local shell in the first window")?, original);
    rig.display.keys(&["alt+F4"])?;
    fixture::until("primary window closes", || {
        Ok(rig
            .display
            .windows()?
            .iter()
            .all(|window| window.id != primary))
    })?;

    rig.display.focus(secondary)?;
    assert_eq!(rig.pane_shell("surviving window")?, original);

    rig.cli(&["client", "do", "palette.open", "--client", "desk"])
        .context("The surviving window must accept the first host command")?;
    rig.cmd("New tab")?;
    let new_tab = rig.pane_shell("new tab in the surviving window")?;
    assert_ne!(new_tab, original);

    let third = open_window(secondary)?;

    // Sway can focus a window without raising it above another floating surface.
    rig.display.resize(third, 760, 360)?;
    rig.display.focus(secondary)?;
    let confirm = "kade.ui.confirm('Continue?', 'desk')";
    rig.check_prompt(secondary, "close-owner", confirm, &["alt+F4"], "cancelled")?;

    rig.display.focus(third)?;
    rig.check_prompt(third, "next-owner", confirm, &["Down", "Return"], "true")?;
    assert_eq!(rig.pane_shell("tab after the prompt")?, new_tab);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_host_restart_preserves_the_selected_tab_and_pane() -> Result<()> {
    let mut rig = Rig::try_new()?;
    fixture::set(&mut rig.display.env, "KADE_RESUME", "1");
    rig.start_host(None)?;
    let (publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    rig.attached_shell()?;

    let session = "Recovery";
    rig.cli(&["session", "new", session])?;
    let first = rig.session_tab(session)?;
    let second = rig.session_tab(session)?;

    rig.pick_session(window, session)?;
    rig.tab_shell(&first).context("First tab before restart")?;
    rig.display.keys(&["alt+2"])?;
    rig.tab_shell(&second)
        .context("Second tab before restart")?;

    rig.pick_result(window, "alt+p", "Split pane right")?;
    let before = rig.pane_shell("new split receives input")?;
    assert_ne!(before.block, second.layout.blocks[0]);

    rig.host.as_mut().context("Missing host")?.stop()?;
    rig.start_host(None)?;
    rig.cli(&[
        "send",
        "--submit",
        &before.terminal,
        r"printf '\033[48;2;12;207;123m          \033[0m\n'",
    ])?;
    fixture::until("the selected split displays the restored shell", || {
        rig.has_color(window, [12, 207, 123], 500)
    })?;

    let after = rig.pane_shell("restored split receives input")?;
    assert_eq!(after.terminal, before.terminal);
    assert_ne!(after.pid, before.pid);

    let split_open = || rig.saved_view(|view| view.contains(&after.terminal));
    fixture::until("the desktop saves the restored split", split_open)?;

    super::while_paused(&publisher, || {
        rig.cli(&["send", "--submit", &after.terminal, "exit"])?;
        fixture::until("only the split closes on the host", || {
            Ok(rig
                .host_tabs()?
                .iter()
                .any(|entry| entry.id == second.id && entry.layout.blocks == second.layout.blocks))
        })?;
        ensure!(
            split_open()?,
            "The desktop received the exit while the publisher was stopped"
        );
        Ok(())
    })?;

    fixture::until("the desktop removes the split", || Ok(!split_open()?))?;
    rig.tab_shell(&second)
        .context("Second tab after closing the restored split")?;

    rig.cmd("exit")?;
    fixture::until("the empty tab closes", || {
        Ok(members(&rig, session)? == BTreeSet::from([first.id])
            && rig.saved_view(|view| {
                !view.contains_block(second.layout.blocks[0])
                    && view.contains_block(first.layout.blocks[0])
            })?)
    })?;
    rig.tab_shell(&first)
        .context("First tab after closing the second tab")?;

    Ok(())
}
