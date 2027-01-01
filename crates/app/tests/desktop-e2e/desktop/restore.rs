use super::Rig;
use super::catalog::View;
use crate::fixture;
use anyhow::{Context as _, Result, ensure};
use kade_client::session::demand::RECENT_PANES;
use kade_protocol::api::session::SessionCreateReceipt;
use serde_json::{Value, json};
use std::fs;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_reopens_same_named_tabs_by_identity() -> Result<()> {
    let rig = Rig::with_host()?;
    let first = rig.host_tabs()?.pop().context("first host tab")?;
    let session = first.session.context("first session")?;
    rig.cli(&["session", "rename", &session.to_string(), "homelab"])?;
    let other: SessionCreateReceipt =
        serde_json::from_str(&rig.cli(&["session", "new", "homelab"])?)?;
    let second = rig.session_tab(&other.id.to_string())?;
    for tab in [&first, &second] {
        rig.cli(&["window", "rename", &tab.id.to_string(), "Editor"])?;
        rig.cli(&["block", "rename", &tab.layout.blocks[0].to_string(), "nvim"])?;
    }

    let (mut app, _) = rig.open_host()?;
    let left = rig.tab_shell(&first)?;
    rig.display.keys(&["alt+2"])?;
    let right = rig.tab_shell(&second)?;
    assert_ne!(left.pid, right.pid);
    fixture::until("the second tab is active", || {
        rig.saved_view(|view| view.active_tab() == Some(second.id))
    })?;
    let saved = View::read(&rig.saved_layout()?)?;
    let titles = saved
        .structure
        .windows
        .iter()
        .map(|w| w.layout.name.as_str());
    assert!(titles.eq(["Editor", "Editor"]));
    app.stop()?;

    let (_app, _) = rig.open_host()?;
    assert_eq!(rig.tab_shell(&second)?, right);
    rig.display.keys(&["alt+1"])?;
    assert_eq!(rig.tab_shell(&first)?, left);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_restart_distinguishes_a_restored_block_from_a_reused_name() -> Result<()> {
    let mut rig = Rig::try_new()?;
    fixture::set(&mut rig.display.env, "KADE_RESUME", "1");
    rig.start_host(None)?;
    let (mut app, _) = rig.open_host()?;
    let first = rig.pane_shell("original shell")?;
    let path = rig.saved_layout()?;
    let original = View::read(&path)?
        .process(&first.terminal)
        .context("saved process")?;
    app.stop()?;

    rig.host.as_mut().context("Missing host")?.stop()?;
    rig.start_host(None)?;
    let (mut app, _) = rig.open_host()?;
    fixture::until("save the new process for the same block", || {
        rig.saved_view(|view| {
            view.process(&first.terminal)
                .is_some_and(|now| now.block == original.block && now.boot != original.boot)
        })
    })?;
    let resumed = rig.pane_shell("same block after both processes restart")?;
    assert_eq!(first.terminal, resumed.terminal);
    assert_ne!(first.pid, resumed.pid);
    app.stop()?;

    rig.host.as_mut().context("Missing host")?.stop()?;
    fixture::set(&mut rig.display.env, "KADE_RESUME", "0");
    rig.start_host(None)?;
    let (_app, _) = rig.open_host()?;
    fixture::until(
        "the selected host window replaces the stale process",
        || {
            rig.saved_view(|view| {
                view.process(&first.terminal)
                    .is_some_and(|now| now.block != original.block && now.boot != original.boot)
            })
        },
    )?;
    let terminals = rig.terminals()?;
    let replacement = terminals
        .iter()
        .find(|row| row.name == first.terminal)
        .context("a new shell with the same name")?;
    assert_ne!(replacement.pid, resumed.pid);
    rig.expect_shell(replacement.pid, "input reaches the new active window")?;
    ensure!(
        rig.terminals()?
            .iter()
            .any(|row| row.pid == replacement.pid && row.attachments == 1)
    );
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_loads_only_visible_and_recent_terminals() -> Result<()> {
    let rig = Rig::try_new()?;
    let (mut app, _) = rig.open(&[])?;
    let first = rig.shell_pid("first shell")?;
    let mut last = first;
    let count = RECENT_PANES + 3;
    for _ in 1..count {
        rig.display.keys(&["alt+t"])?;
        last = rig.shell_pid("new shell")?;
    }
    rig.wait_for_tabs(count)?;
    let attached = |visible, hidden, total| -> Result<bool> {
        let viewers = rig.viewers()?;
        Ok(viewers.len() == count
            && viewers.get(&visible) == Some(&1)
            && viewers.get(&hidden) == Some(&0)
            && viewers.values().sum::<usize>() == total)
    };
    fixture::until("release old viewers without closing their shells", || {
        attached(last, first, RECENT_PANES + 1)
    })?;
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(first, "reattach to the first shell")?;
    app.stop()?;
    let (_app, _) = rig.open(&[])?;
    rig.expect_shell(first, "restore the visible shell")?;
    fixture::until("restore only the visible terminal", || {
        attached(first, last, 1)
    })?;
    rig.display.keys(&[&format!("alt+{count}")])?;
    rig.expect_shell(last, "reattach to a saved background shell")?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_keeps_an_unreadable_layout_and_saves_a_new_one() -> Result<()> {
    let rig = Rig::try_new()?;
    let (mut app, _) = rig.open(&[])?;
    let first = rig.shell_pid("first shell")?;
    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("second shell")?;
    ensure!(first != second);
    app.stop()?;

    let path = rig.saved_layout()?;
    let previous = fs::read(&path)?;
    let valid: Value = serde_json::from_slice(&previous)?;
    ensure!(valid["state"]["tabs"].as_array().context("tabs")?.len() == 2);

    let mut future = valid.clone();
    future["version"] = json!(99);

    let mut detached = valid.clone();
    detached["state"]["tabs"][1]["id"] = json!("fe1a705c276a4d86a72283508f6f40cd");

    let mut duplicate = valid;
    duplicate["state"]["tabs"][1]["id"] = duplicate["state"]["tabs"][0]["id"].clone();

    for (kind, damaged) in [
        ("truncated", previous[..previous.len() / 2].to_vec()),
        ("future", serde_json::to_vec(&future)?),
        ("missing host ID", serde_json::to_vec(&detached)?),
        ("duplicate host ID", serde_json::to_vec(&duplicate)?),
    ] {
        fs::write(&path, &damaged)?;
        let (mut fallback, _) = rig.open(&[])?;
        rig.shell_pid("temporary desktop remains usable")?;
        rig.display.keys(&["alt+1"])?;
        rig.expect_shell(first, "change the selected tab")?;
        rig.display.keys(&["alt+2"])?;
        rig.expect_shell(second, "return to the second tab")?;
        fallback.stop()?;

        ensure!(
            fs::read(path.with_extension("unreadable"))? == damaged,
            "{kind} snapshot was not kept"
        );
        serde_json::from_slice::<Value>(&fs::read(&path)?)
            .with_context(|| format!("The desktop stopped saving after a {kind} snapshot"))?;
    }

    fs::write(&path, previous)?;
    let (_app, _) = rig.open(&[])?;
    rig.expect_shell(second, "second shell restored")?;
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(first, "first shell restored")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_restores_a_minimized_local_split() -> Result<()> {
    let rig = Rig::try_new()?;
    let (mut app, _) = rig.open(&[])?;
    let read = |tag: &str| rig.shell_geometry(tag);
    let dock = read("docked")?;

    rig.palette("New floating terminal")?;
    let overlay = read("overlay")?;
    rig.palette("Split pane right")?;
    let second = read("split")?;
    ensure!(overlay.pid != second.pid && second.size.columns < overlay.size.columns);

    rig.palette("Minimize floating pane")?;
    ensure!(read("underneath")? == dock);
    app.stop()?;

    let (_app, _) = rig.open(&[])?;
    let after = read("after")?;
    ensure!(
        after == dock,
        "expected {dock:?} under minimized split, got {after:?}"
    );

    rig.palette("Restore floating pane")?;
    let restored = read("visible")?;
    ensure!(restored.pid == overlay.pid && restored.size.columns < overlay.size.columns);
    rig.display.keys(&["alt+l"])?;
    ensure!(read("right")? == second);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_without_a_snapshot_opens_the_full_host_split() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let (mut first, _) = rig.open(&[])?;
    let left = rig.shell_pid("the original terminal")?;
    rig.palette("Split pane right")?;
    let right = rig.shell_pid("the new terminal")?;
    ensure!(left != right);

    fixture::until("one host tab holds both terminals", || {
        let tabs = rig.host_tabs()?;
        Ok(matches!(&*tabs, [tab] if tab.layout.blocks.len() == 2))
    })?;

    let state = rig.path("second-desktop");
    fixture::set(&mut rig.display.env, "XDG_STATE_HOME", state);
    let (_second, _) = rig.open(&[])?;
    fixture::until("both windows attach to both terminals", || {
        let viewers = rig.viewers()?;
        Ok(viewers.get(&left) == Some(&2) && viewers.get(&right) == Some(&2))
    })?;
    first.stop()?;
    rig.expect_shell(right, "the new window inherits the focused block")?;
    rig.display.keys(&["alt+h"])?;
    rig.expect_shell(left, "the first terminal is still running")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_only_one_window_saves_the_layout() -> Result<()> {
    let rig = Rig::try_new()?;
    let (mut owner, first) = rig.open(&[])?;
    let original = rig.shell_pid("primary shell")?;
    let path = rig.saved_layout()?;

    let (mut second, _) = rig.open(&[])?;
    rig.display.keys(&["alt+t"])?;
    let temporary = rig.shell_pid("second window's temporary tab")?;
    ensure!(temporary != original);
    second.stop()?;

    fixture::until(
        "the owner checkpoints the second window's confirmed tab",
        || {
            let saved = View::read(&path)?;
            Ok(saved.tab_count() == 2 && saved.host_tab(1) == saved.active_tab())
        },
    )?;

    rig.display.focus(first)?;
    rig.display.keys(&["alt+t"])?;
    let saved = rig.shell_pid("primary window's next tab")?;
    ensure!(saved != original && saved != temporary);
    owner.stop()?;

    let (_app, _) = rig.open(&[])?;
    rig.expect_shell(saved, "last saved tab")?;
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(original, "original tab")?;

    Ok(())
}
