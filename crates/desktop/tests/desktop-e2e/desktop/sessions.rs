use super::catalog::View;
use super::{PaneShell, Rig};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use std::fs;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_restores_all_tabs_and_the_selected_shell_together() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (mut app, window) = rig.open(&[])?;
    let first = rig.shell_pid("the first local session")?;
    rig.accessible(&["New session", "press"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Release")?;
    rig.wait_for_tabs(2)?;
    let second = rig.shell_pid("the second local session")?;
    assert_ne!(first, second);
    rig.pick_session(window, "All tabs")?;
    rig.display.keys(&["alt+2"])?;
    rig.expect_shell(second, "the second tab in All tabs")?;
    fixture::until("the desktop saves All tabs", || {
        rig.saved_view(|view| view.preferences.session_scope.is_none())
    })?;
    app.stop()?;

    let (mut restored, window) = rig.open(&[])?;
    rig.expect_shell(second, "restart restores the tab from the second session")?;
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(first, "All tabs still includes the first session")?;
    rig.pick_session(window, "Release")?;
    rig.expect_shell(second, "the selected session opens its tab")?;
    fixture::until("the desktop saves the session filter", || {
        rig.saved_view(|view| view.preferences.session_scope.is_some())
    })?;
    restored.stop()?;

    let (_filtered, _) = rig.open(&[])?;
    rig.expect_shell(second, "restart restores the selected session")?;
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(second, "the first shortcut stays in the selected session")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_two_windows_restore_separate_views_before_early_input() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (mut app, all) = rig.open(&[])?;
    let display = &rig.display;
    display.resize(all, 900, 640)?;
    let first = rig.shell_pid("first local shell")?;
    rig.accessible(&["New session", "press"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Release")?;
    rig.wait_for_tabs(2)?;
    let second = rig.shell_pid("release shell")?;
    assert_ne!(first, second);
    rig.pick_session(all, "All tabs")?;
    display.keys(&["alt+2"])?;
    rig.expect_shell(second, "release tab before another view opens")?;

    rig.palette("Open tab in new window")?;
    let release = super::navigation::other_window(&rig, all, app.0.id())?;
    display.focus(release)?;
    display.resize(release, 1150, 740)?;
    rig.expect_shell(second, "the new window opens the same shell")?;
    rig.palette("Mute tab")?;
    rig.palette("Mark tab unread")?;
    display.keys(&["alt+s"])?;
    display.focus(all)?;
    display.keys(&["alt+1"])?;
    rig.expect_shell(first, "the first window still shows All tabs")?;

    let path = rig.path("data/kade/hosts/open-hosts.json");
    let saved = || -> Result<bool> {
        let state: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        let Some(windows) = state["open"].as_array() else {
            return Ok(false);
        };
        let [all, release] = windows.as_slice() else {
            return Ok(false);
        };
        let all_view = &all["views"]["local"];
        let release_view = &release["views"]["local"];
        Ok(all_view["session_scope"].is_null()
            && all_view["sidebar_open"] == true
            && release_view["session_scope"].is_string()
            && release_view["sidebar_open"] == false
            && all["tab"] != release["tab"])
    };
    fixture::until("two independent views of one local host", saved)?;
    let marked = || rig.saved_view(|view| view.tab_flags().eq([(false, false), (true, true)]));
    fixture::until("the other window saves mute and unread marks", marked)?;
    app.stop()?;

    let early = rig.path("early-pid");
    let (_restored, all, release) = super::while_pid_paused(rig.server_pid()?, || {
        let (restored, a) = rig.open(&[])?;
        let b = super::navigation::other_window(&rig, a, restored.0.id())?;
        let (all, release) = if display.geometry(a)?.width < display.geometry(b)?.width {
            (a, b)
        } else {
            (b, a)
        };
        display.focus(all)?;
        rig.cmd(&format!("echo $$ >> {}", fixture::shell_path(&early)))?;
        Ok((restored, all, release))
    })?;
    let pid = fixture::nonempty(&early, "early input in the restored front window")?;
    assert_eq!(pid.trim(), first.to_string());
    rig.expect_shell(first, "the front window restores the first tab")?;
    fixture::until("each window restores its filter and sidebar", saved)?;
    fixture::until(
        "restart keeps the unread mark on the background tab",
        marked,
    )?;
    display.keys(&["alt+2"])?;
    rig.expect_shell(second, "All tabs still includes Release")?;
    fixture::until("opening the marked tab clears only its unread mark", || {
        rig.saved_view(|view| view.tab_flags().eq([(false, false), (true, false)]))
    })?;
    display.focus(release)?;
    display.keys(&["alt+1"])?;
    rig.expect_shell(second, "the other window stays in Release")?;
    display.focus(all)?;
    display.keys(&["alt+1"])?;
    rig.expect_shell(first, "the views stay independent")?;
    assert_eq!(fs::read_to_string(early)?.lines().count(), 1);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_named_sessions() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (mut app, _) = rig.open(&["--local"])?;
    let first = rig.shell_pid("first local tab")?;
    rig.wait_for_tabs(1)?;

    let path = rig.saved_layout()?;
    let view = || View::read(&path);
    let original = view()?.session(0).context("No default session")?.clone();
    ensure!(original.name.contains('-'));
    rig.accessible(&[&original.name])?;

    rig.display.keys(&["alt+p"])?;
    rig.display.type_text("Rename session", 4)?;
    rig.accessible(&["Rename session"])?;
    rig.display.keys(&["Return"])?;
    rig.accessible(&["Find a session…"])?;
    rig.display.keys(&["Return"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Fieldwork-old")?;
    rig.accessible(&["Fieldwork-old"])?;
    fixture::until("rename preserves the session ID", || {
        Ok(view()?
            .session(0)
            .is_some_and(|s| s.id == original.id && s.name == "Fieldwork-old"))
    })?;
    rig.expect_shell(first, "rename preserves the shell")?;
    let initial = rig.shell("initial", "\"$PWD\"", "session default directory")?;
    let project = rig.path("project directory");
    fs::create_dir(&project)?;
    rig.cmd(&format!("cd {}", fixture::shell_path(&project)))?;
    let current = rig.shell("current", "\"$PWD\"", "changed directory")?;
    assert_eq!(current.trim_end(), project.to_str().unwrap());

    rig.accessible(&["New session", "press"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Fieldwork")?;
    rig.wait_for_tabs(2)?;
    let second = rig.shell_pid("tab in a new session")?;
    ensure!(second != first);
    assert_eq!(
        rig.shell("fresh", "\"$PWD\"", "new session directory")?,
        initial
    );

    rig.cmd(&format!("cd {}", fixture::shell_path(&project)))?;
    assert_eq!(
        rig.shell("source", "\"$PWD\"", "active shell directory")?,
        current
    );
    rig.display.keys(&["alt+t"])?;
    rig.wait_for_tabs(3)?;
    let third = rig.shell_pid("new tab in the same session")?;
    ensure!(third != first && third != second);
    assert_eq!(
        rig.shell("inherited", "\"$PWD\"", "new tab directory")?,
        current
    );

    let saved = view()?;
    assert_eq!(saved.session(1), saved.session(2));
    assert_eq!(saved.session(2).unwrap().name, "Fieldwork");

    rig.display.keys(&["alt+F4"])?;
    app.exited_cleanly()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.expect_shell(third, "restart restores the active tab")?;

    rig.pick_session(window, "Fieldwork-old")?;
    rig.expect_shell(first, "session picker returns to the first shell")?;
    rig.pick_session(window, "Fieldwork")?;
    fixture::until("exact name wins over an earlier prefix", || {
        Ok(view()?.preferences.session_scope == Some(saved.session(1).unwrap().id))
    })?;
    rig.display.keys(&["alt+2"])?;
    rig.expect_shell(third, "tab numbers respect the current session")?;

    rig.palette("Move tab to session")?;
    rig.accessible(&["Find a session…"])?;
    rig.cmd("Fieldwork-old")?;
    fixture::until("scope follows the moved tab", || {
        let view = view()?;
        Ok(view.preferences.session_scope == Some(original.id)
            && view.session(0) == view.session(1))
    })?;
    rig.expect_shell(third, "moving a tab preserves the shell")?;

    rig.palette("Close tab")?;
    rig.wait_for_tabs(2)?;
    rig.expect_shell(first, "close keeps the session in focus")?;
    rig.palette("Undo close")?;
    rig.wait_for_tabs(3)?;
    rig.expect_shell(third, "undo restores the moved shell")?;

    rig.pick_session(window, "Fieldwork")?;
    rig.expect_shell(second, "the other session is unchanged")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_session_close_does_not_send_input_to_another_session() -> Result<()> {
    close_from_session(false)?;
    close_from_session(true)
}

fn close_from_session(scoped: bool) -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open(&["--local"])?;
    let first = rig.shell_pid("unrelated shell")?;

    rig.palette("New session")?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Deploy")?;
    rig.wait_for_tabs(2)?;

    if scoped {
        rig.pick_session(window, "Deploy")?;
    } else {
        ensure!(rig.saved_view(|view| view.preferences.session_scope.is_none())?);
    }

    let second = rig.shell_pid("only tab in Deploy")?;
    ensure!(first != second);
    let server = rig.server_pid()?;
    let marker = rig.path("wrong-session");
    super::while_pid_paused(server, || {
        rig.palette("Close tab")?;
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&marker)))?;
        ensure!(!marker.exists());
        Ok(())
    })?;

    rig.wait_for_tabs(1)?;
    if scoped {
        ensure!(rig.saved_view(|view| {
            view.preferences.session_scope.is_some()
                && view
                    .session(0)
                    .is_some_and(|entry| view.preferences.session_scope != Some(entry.id))
        })?);
        rig.pick_session(window, "All tabs")?;
    } else {
        rig.cmd(&format!("echo $$ > {}", fixture::shell_path(&marker)))?;
    }

    rig.display.keys(&["Escape"])?;
    rig.expect_shell(first, "return to the first shell")?;
    ensure!(
        !marker.exists(),
        "input crossed a session boundary or ran in a closing tab"
    );

    rig.palette("Undo close")?;
    rig.wait_for_tabs(2)?;
    rig.expect_shell(second, "undo restores the closed terminal")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_restored_tabs_keep_their_shells_and_follow_session_order() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (mut initial, _) = rig.open(&["--local"])?;
    let first = rig.shell_pid("first shell")?;
    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("second shell")?;
    rig.wait_for_tabs(2)?;
    rig.display.keys(&["alt+F4"])?;
    initial.exited_cleanly()?;

    let path = rig.saved_layout()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.expect_shell(second, "reopening keeps the selected shell")?;
    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(first, "reopening keeps the first shell")?;

    let view = || View::read(&path);
    fixture::until("restored tabs share their session", || {
        let saved = view()?;
        Ok(saved.session(0).is_some() && saved.session(0) == saved.session(1))
    })?;
    let group = view()?.session(0).unwrap().name.clone();

    rig.accessible(&["New session", "press"])?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Release")?;
    rig.wait_for_tabs(3)?;
    let release = rig.shell_pid("the first Release shell")?;

    rig.accessible(&[&format!("New tab in {group}"), "press"])?;
    rig.wait_for_tabs(4)?;
    let third = rig.shell_pid("new tab under the earlier session")?;
    ensure!(third != release && third != first && third != second);

    rig.display.keys(&["alt+4"])?;
    rig.expect_shell(release, "the fourth visible tab belongs to Release")?;
    rig.display.keys(&["alt+3"])?;
    rig.expect_shell(third, "the third visible tab belongs to the first session")?;

    rig.pick_session(window, "Release")?;
    rig.palette("Move session up")?;
    fixture::until("Release is the first session", || {
        Ok(view()?
            .session(0)
            .is_some_and(|session| session.name == "Release"))
    })?;

    rig.pick_session(window, "All tabs")?;
    rig.display.keys(&["Escape", "alt+1"])?;
    rig.expect_shell(release, "the active shell follows the group")?;
    rig.display.keys(&["alt+2"])?;
    rig.expect_shell(first, "moving the group preserves its tab order")?;

    Ok(())
}
