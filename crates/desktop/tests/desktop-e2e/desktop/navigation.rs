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
