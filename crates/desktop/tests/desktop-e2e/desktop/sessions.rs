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

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sessions() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let (mut app, _) = rig.open_host()?;
    rig.shell_pid("host shell is ready")?;

    let session = rig.create_empty_session("Release")?;
    let blocked = rig.path("input-before-session-tab");
    rig.cmd(&format!(
        "echo wrong-tab > {}",
        fixture::shell_path(&blocked)
    ))?;

    rig.display.keys(&["Escape", "alt+t"])?;
    let grouped = fixture::wait("tab is in the named session", WAIT, || {
        Ok(rig
            .host_tabs()?
            .into_iter()
            .find(|tab| tab.session == Some(session)))
    })?;

    let name = rig.terminal_name(grouped.layout.blocks[0])?;
    fixture::until("new tab has a desktop attachment", || {
        Ok(rig
            .terminals()?
            .iter()
            .any(|row| row.name == name && row.attachments > 0))
    })?;
    let shell = rig.tab_shell(&grouped)?;

    rig.display.keys(&["alt+F4"])?;
    app.exited_cleanly()?;
    let (_app, window) = rig.open_host()?;
    rig.display.keys(&["alt+1"])?;
    assert_eq!(
        rig.tab_shell(&grouped)?,
        shell,
        "tab shortcut stays within the session"
    );

    rig.palette("Move tab to session")?;
    rig.accessible(&["Find a session…"])?;
    rig.filter_picker(window, "No session")?;
    rig.display.keys(&["Return"])?;
    fixture::until("move removes the session link", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .any(|tab| tab.id == grouped.id && tab.session.is_none()))
    })?;

    rig.pick_session(window, "All tabs")?;
    rig.display.keys(&["Escape"])?;
    assert_eq!(
        rig.tab_shell(&grouped)?,
        shell,
        "moving a tab keeps the same shell"
    );

    rig.palette("Remove empty session")?;
    rig.accessible(&["Select an empty session to remove…"])?;
    rig.filter_picker(window, "Release")?;
    rig.display.keys(&["Return"])?;
    fixture::until("empty session is removed", || {
        Ok(rig.host_sessions()?.iter().all(|s| s.id != session))
    })?;

    let (first, second) = history(&rig, window)?;
    undo(&rig, &first, &second)?;
    ensure!(
        !blocked.exists(),
        "An empty session sent input to the previous tab"
    );

    Ok(())
}

fn history(rig: &Rig, window: u64) -> Result<(PaneShell, PaneShell)> {
    rig.cli(&["session", "new", "Operations"])?;
    let first = rig.session_tab("Operations")?;
    let second = rig.session_tab("Operations")?;

    rig.pick_session(window, "Operations")?;
    let first = rig.tab_shell(&first)?;
    rig.display.keys(&["alt+2"])?;
    let second = rig.tab_shell(&second)?;
    assert_ne!(first.pid, second.pid);

    rig.cli(&["session", "new", "Deploy"])?;
    let deploy = rig.session_tab("Deploy")?;
    rig.pick_session(window, "Deploy")?;
    let current = rig.tab_shell(&deploy)?;

    rig.palette("Move session up")?;
    fixture::until("session order changes on the host", || {
        Ok(rig
            .host_sessions()?
            .windows(2)
            .any(|pair| pair[0].name == "Deploy" && pair[1].name == "Operations"))
    })?;

    rig.display.keys(&["alt+u"])?;
    assert_eq!(
        rig.pane_shell("back restores the previous session and pane")?,
        second
    );
    rig.display.keys(&["alt+i"])?;
    assert_eq!(rig.pane_shell("forward returns to Deploy")?, current);

    rig.pick_session(window, "Operations")?;
    assert_eq!(
        rig.pane_shell("session remembers its last active pane")?,
        second
    );

    rig.palette("Rename session")?;
    rig.accessible(&["Find a session…"])?;
    rig.cmd("Deploy")?;
    rig.accessible(&["Session name…"])?;
    rig.cmd("Launch")?;
    fixture::until("another session is renamed", || {
        Ok(rig
            .host_sessions()?
            .iter()
            .any(|session| session.name == "Launch" && Some(session.id) == deploy.session))
    })?;
    assert_eq!(
        rig.pane_shell("renaming another session keeps focus")?,
        second
    );

    Ok((first, second))
}

fn undo(rig: &Rig, first: &PaneShell, second: &PaneShell) -> Result<()> {
    let listed = || -> Result<bool> {
        Ok(rig
            .host_sessions()?
            .iter()
            .any(|session| session.name == "Operations"))
    };

    let tabs = || rig.session_tabs("Operations");
    let contains = |pane: &PaneShell| -> Result<bool> {
        Ok(tabs()?
            .iter()
            .any(|tab| tab.layout.blocks.contains(&pane.block)))
    };

    rig.palette("Close session")?;
    fixture::until("the session and both tabs close together", || {
        Ok(!listed()? && rig.host_tabs()?.len() == 3)
    })?;

    rig.palette("Undo close")?;
    fixture::until("both tabs return to the session", || {
        Ok(listed()? && tabs()?.len() == 2)
    })?;
    assert_eq!(&rig.pane_shell("restore the same shell")?, second);
    rig.display.keys(&["alt+1"])?;
    assert_eq!(&rig.pane_shell("restore the session scope")?, first);

    let view = rig.saved_layout()?;
    let saved = || View::read(&view);
    let restored = || Ok(contains(first)? && saved()?.contains(&first.terminal));

    rig.palette("Close pane")?;
    fixture::until("only the second tab remains", || {
        let tabs = tabs()?;
        Ok(tabs.len() == 1
            && tabs[0].layout.blocks.contains(&second.block)
            && !saved()?.contains(&first.terminal))
    })?;
    rig.display.keys(&["alt+1"])?;
    assert_eq!(&rig.pane_shell("focus the remaining tab")?, second);

    rig.palette("Close tab")?;
    fixture::until("the session is empty", || Ok(tabs()?.is_empty()))?;
    rig.palette("Close session")?;
    fixture::until("the empty session closes", || Ok(!listed()?))?;

    rig.palette("Undo close")?;
    fixture::until("the empty session returns", listed)?;
    ensure!(tabs()?.is_empty());

    rig.palette("Undo close")?;
    fixture::until("the second tab returns", || contains(second))?;
    assert_eq!(&rig.pane_shell("restore the second shell")?, second);

    rig.palette("Undo close")?;
    fixture::until("the first pane returns", restored)?;
    assert_eq!(&rig.pane_shell("focus the restored pane")?, first);

    rig.palette("Close pane")?;
    fixture::until("the first pane closes again", || Ok(!contains(first)?))?;
    rig.palette("Close session")?;
    fixture::until("the session closes on all clients", || {
        Ok(!listed()? && saved()?.preferences.session_scope.is_none())
    })?;

    let denied = rig.cli(&["session", "undo", "Operations"]).unwrap_err();
    ensure!(
        format!("{denied:#}").contains("No recent close for this session in the CLI history"),
        "Unexpected CLI Undo result. {denied:#}"
    );
    ensure!(!listed()?);
    rig.palette("Undo close")?;
    fixture::until("the desktop restores its own session", || {
        Ok(listed()? && contains(second)?)
    })?;
    rig.palette("Undo close")?;
    fixture::until(
        "the earlier pane close remains in the desktop history",
        restored,
    )?;

    rig.palette("Close pane")?;
    fixture::until(
        "desktop closes the pane before the remote session close",
        || Ok(!saved()?.contains(&first.terminal)),
    )?;

    rig.cli(&["session", "close", "Operations"])?;
    rig.palette("Undo close")?;
    rig.accessible(&["Find a tab…"])?;
    rig.display.keys(&["Escape"])?;

    rig.cli(&["session", "undo", "Operations"])?;
    ensure!(
        !contains(first)?,
        "Session undo also restored a separately closed pane"
    );

    rig.palette("Undo close")?;
    fixture::until(
        "retry restores the pane after its session returns",
        restored,
    )?;
    assert_eq!(&rig.pane_shell("retry restores the same shell")?, first);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_quick_terminal_keeps_its_session_until_the_host_confirms_the_tab() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config(
        r#"return {shortcuts = {bindings = {["ctrl+alt+j"] = "terminal.toggle_quick"}}}"#,
    )?;

    let (_app, _) = rig.open_host()?;
    let main = rig.shell_pid("the main terminal is ready")?;

    let session = rig.create_empty_session("Notes")?;
    rig.display.keys(&["alt+t"])?;
    let first = rig.pane_shell("the first session tab is ready")?;
    assert_ne!(first.pid, main);

    let toggle = "ctrl+alt+j";
    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.display.keys(&[toggle, toggle, toggle, "alt+p"])?;
        rig.accessible(&["Find commands, tabs, panes, or hosts…"])?;
        rig.display.keys(&["Escape"])
    })?;

    let scratch = rig.pane_shell("the quick terminal is ready")?;
    assert_ne!(scratch.pid, first.pid);
    rig.display.keys(&["alt+1"])?;
    assert_eq!(rig.pane_shell("the tab shortcut stays in Notes")?, first);
    ensure!(rig.saved_view(|view| view.preferences.session_scope == Some(session))?);

    rig.display.keys(&[toggle])?;
    assert_eq!(
        rig.pane_shell("the quick terminal keeps its shell")?,
        scratch
    );

    rig.display.keys(&[toggle])?;
    assert_eq!(
        rig.pane_shell("the shortcut returns to the session")?,
        first
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_closing_sibling_tabs_respects_a_pending_session() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open_host()?;
    let main = rig.pane_shell("the ungrouped shell is ready")?;

    let session = rig.create_empty_session("Release")?;
    rig.display.keys(&["alt+t"])?;
    let first = rig.pane_shell("the first session tab is ready")?;
    rig.wait_for_tabs(2)?;

    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.display.keys(&["alt+t"])?;
        fixture::wait("the pending tab is selected", WAIT, || {
            rig.sidebar_tabs::<2>(window, 1)
        })?;
        ensure!(rig.saved_view(|view| view.tab_count() == 2)?);
        rig.display.keys(&["alt+p"])?;
        rig.display.type_text("Close other tabs", 4)?;
        rig.accessible(&["Close other tabs", "press"])?;
        rig.accessible(&[
            "Pane actions",
            "without",
            "Find commands, tabs, panes, or hosts…",
        ])
    })?;

    let last = rig.pane_shell("the new tab accepts input")?;
    assert_ne!(last, first);
    rig.wait_for_tabs(2)?;
    rig.screenshot(Some(window), "session-sibling-closed.png")?;
    ensure!(
        rig.saved_view(|view| view.contains(&main.terminal))?,
        "Close other tabs removed the ungrouped terminal"
    );

    fixture::until("only the new tab remains in the session", || {
        let tabs = rig.session_tabs("Release")?;
        Ok(tabs.len() == 1 && tabs[0].layout.blocks == [last.block])
    })?;
    ensure!(rig.saved_view(|view| view.preferences.session_scope == Some(session))?);

    rig.palette("Undo close")?;
    rig.wait_for_tabs(3)?;
    assert_eq!(rig.pane_shell("undo returns to the closed sibling")?, first);
    rig.screenshot(Some(window), "session-sibling-restored.png")?;

    rig.pick_session(window, "All tabs")?;
    rig.display.keys(&["alt+1"])?;
    assert_eq!(rig.pane_shell("the ungrouped shell stays open")?, main);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_focus_history_and_quick_terminal_restore_the_session_filter() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config(
        r#"return {shortcuts = {bindings = {["ctrl+alt+j"] = "terminal.toggle_quick"}}}"#,
    )?;

    let (_app, window) = rig.open_host()?;
    let main = rig.pane_shell("the ungrouped shell is ready")?;
    let toggle = "ctrl+alt+j";
    rig.display.keys(&[toggle])?;
    let scratch = rig.pane_shell("the quick terminal is ready")?;
    assert_ne!(scratch, main);

    let session = rig.create_empty_session("Release")?;
    rig.display.keys(&[toggle])?;
    assert_eq!(
        rig.pane_shell("show the quick terminal from Release")?,
        scratch
    );

    rig.display.keys(&[toggle])?;
    fixture::until("the empty session is visible again", || {
        rig.saved_view(|view| view.preferences.session_scope == Some(session))
    })?;

    rig.display.keys(&["alt+t"])?;
    let work = rig.pane_shell("the session tab is ready")?;
    assert_ne!(work, main);
    assert_ne!(work, scratch);

    for (back, forward) in [("alt+u", "alt+i"), (toggle, toggle)] {
        rig.display.keys(&[back])?;
        assert_eq!(
            rig.pane_shell("visit the ungrouped quick terminal")?,
            scratch,
            "{back}"
        );

        rig.display.keys(&[forward])?;
        assert_eq!(rig.pane_shell("return to the same tab")?, work, "{forward}");
        rig.display.keys(&["alt+1"])?;
        assert_eq!(rig.pane_shell("Alt+1 stays in Release")?, work, "{forward}");
        ensure!(rig.saved_view(|view| view.preferences.session_scope == Some(session))?);
    }

    rig.pick_session(window, "All tabs")?;
    rig.display.keys(&["alt+1"])?;
    assert_eq!(
        rig.pane_shell("Alt+1 selects the main shell in All tabs")?,
        main
    );

    rig.display.keys(&["alt+u"])?;
    assert_eq!(
        rig.pane_shell("back restores the tab with the updated filter")?,
        work
    );
    rig.display.keys(&["alt+1"])?;
    assert_eq!(rig.pane_shell("All tabs stays selected")?, main);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_shortcuts_can_reselect_a_pending_session_tab() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let main = rig.pane_shell("the main terminal is ready")?;

    let session = rig.create_empty_session("Release")?;
    rig.display.keys(&["alt+t"])?;
    let first = rig.pane_shell("the first session shell is ready")?;
    assert_ne!(first, main);
    rig.wait_for_tabs(2)?;

    super::while_paused(rig.host.as_ref().context("Missing host")?, || {
        rig.display.keys(&["alt+t"])?;
        fixture::wait("the new session tab is pending", WAIT, || {
            rig.sidebar_tabs::<2>(window, 1)
        })?;

        for (keys, index) in [
            (&["alt+1"][..], 1),
            (&["alt+2"], 2),
            (&["alt+bracketleft"], 1),
            (&["alt+bracketright"], 2),
            (&["alt+1"], 1),
            (&["alt+shift+w", "Down", "Return"], 2),
        ] {
            rig.display.keys(keys)?;
            fixture::wait(
                &format!("{keys:?} selects tab {index} in Release"),
                WAIT,
                || rig.sidebar_tabs::<2>(window, index - 1),
            )?;
            ensure!(rig.saved_view(|view| view.tab_count() == 2)?);
        }

        Ok(())
    })?;

    let next = rig.pane_shell("the second tab receives the next command")?;
    assert_ne!(next, first, "the picker missed the opening tab");
    assert_ne!(next, main);
    fixture::until("the confirmed session tab is saved", || {
        rig.saved_view(|view| {
            view.tab_count() == 3
                && view.active_tab() == view.host_tab(2)
                && view.preferences.session_scope == Some(session)
        })
    })?;

    rig.display.keys(&["alt+1"])?;
    assert_eq!(rig.pane_shell("the first tab is unchanged")?, first);

    Ok(())
}
