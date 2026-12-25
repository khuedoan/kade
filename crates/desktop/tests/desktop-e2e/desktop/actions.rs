use super::Rig;
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::framing::COMMAND;
use std::fs;
use std::path::Path;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_directory_picker() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let host = rig.session_dir();
    let args = ["--host-dir", host.to_str().context("Invalid host path")?];
    fixture::set(
        &mut rig.display.env,
        "KADE_SOCKET",
        "/tmp/unused-parent-workspace.socket",
    );

    let folder = rig.path("folder with spaces");
    fs::create_dir_all(folder.join("backend/api"))?;
    fs::create_dir(folder.join("frontend"))?;

    for (mode, args) in [("local", &[][..]), ("host", &args[..])] {
        let (mut app, window) = rig.open(args)?;
        rig.shell_pid("shell accepts input")?;

        if mode == "local" {
            let socket = rig.shell("socket", "$KADE_SOCKET", "check the server socket")?;
            ensure!(Path::new(socket.trim()) == rig.local_endpoint(), "{socket}");
        }

        rig.palette("Go to directory")?;
        rig.cmd(folder.to_str().context("Invalid directory")?)?;
        rig.display.type_text("backend", 6)?;

        rig.accessible(&[
            "backend",
            "without",
            "frontend",
            "Open terminal here",
            "Parent directory",
        ])?;

        rig.display.keys(&["Return"])?;
        rig.accessible(&["api"])?;
        rig.accessible(&["Parent directory"])?;
        rig.accessible(&["Open terminal here"])?;

        rig.display.keys(&["Return"])?;
        fixture::wait("the new directory tab is selected", WAIT, || {
            rig.sidebar_tabs::<2>(window, 1)
        })?;
        let cwd = rig.shell(mode, "$PWD", "shell opened in selected directory")?;
        ensure!(
            Path::new(cwd.trim()) == folder.join("backend"),
            "{mode} directory is {cwd}"
        );

        rig.display.keys(&["alt+F4"])?;
        app.exited_cleanly()?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_reopened_directory_picker_discards_the_previous_reply() -> Result<()> {
    use super::connection::Proxy;
    use kade_protocol::api::framing;
    use kade_protocol::frame;
    use std::io::Read as _;
    use std::os::unix::net::UnixStream;

    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let next = rig.path("next");
    fs::create_dir_all(next.join("new folder/inside"))?;
    let (_app, window) = rig.open_host()?;
    let original = rig.shell_pid("the original tab")?;

    let proxy = Proxy::replace(rig.endpoint())?;
    rig.palette("Go to directory")?;
    let mut first = proxy.next_connection()?;
    drop(proxy);

    let mut host = UnixStream::connect(rig.endpoint())?;
    host.set_read_timeout(Some(WAIT))?;
    let relay = |from: &mut UnixStream, to: &mut UnixStream, expected| -> Result<()> {
        let (op, data) = frame::read_frame(from)?;
        assert_eq!(op, expected);
        frame::write_frame(to, op, &data)?;
        Ok(())
    };

    relay(&mut first, &mut host, framing::PROBE)?;
    relay(&mut host, &mut first, framing::PROBE)?;
    relay(&mut first, &mut host, COMMAND)?;

    rig.display.keys(&["Escape"])?;
    rig.palette("Go to directory")?;
    rig.cmd(next.to_str().context("Invalid directory")?)?;
    rig.accessible(&["new folder"])?;

    relay(&mut host, &mut first, b'm')?;
    relay(&mut host, &mut first, b'x')?;
    assert_eq!(first.read(&mut [0])?, 0);

    rig.display.type_text("new folder", 4)?;
    rig.accessible(&["new folder", "press"])?;
    rig.accessible(&["inside"])?;
    rig.accessible(&["Open terminal here", "press"])?;
    fixture::wait("the chosen directory tab is selected", WAIT, || {
        rig.sidebar_tabs::<2>(window, 1)
    })?;
    let cwd = rig.shell("opened", "$PWD", "the folder from the second listing")?;
    assert_eq!(Path::new(cwd.trim()), next.join("new folder"));

    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(original, "the first shell is still open")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_clipboard_follows_the_focused_terminal() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, _) = rig.open_host()?;
    let left = rig.shell_pid("left pane")?;
    let signal = rig.path("write-clipboard");
    let done = rig.path("clipboard-written");
    rig.cmd(&format!(
        r"while [ ! -f {} ]; do sleep .02; done; printf '\033]52;c;bGVmdA==\007'; touch {}",
        fixture::shell_path(&signal),
        fixture::shell_path(&done)
    ))?;
    rig.palette("Split pane right")?;
    rig.shell_pid("right pane")?;
    rig.cmd(r"printf '\033]52;c;cmlnaHQ=\007'")?;
    rig.display.expect_clipboard("right")?;

    fs::write(&signal, [])?;
    fixture::until("the background terminal copied text", || Ok(done.exists()))?;
    rig.palette("Focus left")?;
    rig.expect_shell(left, "the first pane regains focus")?;
    rig.expect_line("right", || rig.display.keys(&["ctrl+shift+v", "Return"]))?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_workspace_actions() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    rig.display.resize(window, 1150, 700)?;
    rig.shell_pid("first shell")?;
    rig.display.keys(&["alt+t"])?;
    let original = rig.shell_pid("new tab shell")?;

    for (set, clear) in [
        ("Mute tab", "Unmute tab"),
        ("Mark tab unread", "Mark tab read"),
    ] {
        rig.palette(set)?;
        rig.display.keys(&["alt+p"])?;
        rig.display.type_text(clear, 6)?;
        fixture::until("the inverse tab action is available", || {
            rig.picker_has_selection(window, 70)
        })?;
        rig.display.keys(&["Return"])?;
    }

    rig.expect_shell(original, "tab actions keep focus")?;

    rig.palette("Rename pane")?;
    rig.cmd("Night shift")?;
    rig.palette("Split pane left")?;
    let left = rig.shell_pid("left split has a new shell")?;
    ensure!(left != original);

    let floating = |visible| {
        fixture::until("the floating pane visibility changes", || {
            let frame = rig.pixels(window)?;
            let top = frame.height() / 7;
            let edge = (500..800).all(|x| frame.get_pixel(x, top).0 == super::FLOAT_EDGE);
            Ok(edge == visible)
        })
    };

    rig.palette("Float or dock pane")?;
    floating(true)?;
    rig.palette("Minimize floating pane")?;
    floating(false)?;
    rig.expect_shell(original, "dock regains focus")?;

    rig.palette("Restore floating pane")?;
    floating(true)?;
    rig.expect_shell(left, "same floating shell returns")?;

    rig.display.keys(&["alt+o"])?;
    rig.cmd("Night shift")?;
    rig.expect_shell(original, "pane picker uses the custom label")?;

    rig.palette("Split pane up")?;
    let kept = rig.shell_pid("upper split")?;
    ensure!(kept != left && kept != original);

    rig.palette("Close other panes")?;
    fixture::until("only the upper pane remains in the tab", || {
        Ok(rig.viewers()?.values().filter(|n| **n > 0).count() == 2)
    })?;
    rig.expect_shell(kept, "kept shell")?;

    rig.cli(&[
        "window",
        "new",
        "--session",
        &rig.host_sessions()?[0].name,
        "--env",
        "KADE_SAMPLE=focus",
        "--label",
        "Focus test",
        "--focus",
    ])?;
    fixture::until("CLI tab receives an attachment", || {
        Ok(rig.viewers()?.values().filter(|n| **n > 0).count() == 3)
    })?;
    ensure!(
        rig.shell("requested", "$KADE_SAMPLE", "CLI focused the new shell")?
            .trim()
            == "focus"
    );

    rig.palette("Close tabs to the left")?;
    fixture::until("close to the left keeps the focused tab", || {
        Ok(rig.viewers()?.values().filter(|n| **n > 0).count() == 1)
    })?;
    ensure!(
        rig.shell(
            "still-focused",
            "$KADE_SAMPLE",
            "selected shell is unchanged"
        )?
        .trim()
            == "focus"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_remote_paths() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;

    let folder = rig.path("team's notes");
    fs::create_dir(&folder)?;
    let file = folder.join("release $(exit 1).txt");
    fs::write(&file, "first release")?;

    let (_publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    rig.wait_for_host(window, "Build machine")?;
    let pid = rig.shell_pid("remote shell")?;
    let path = folder.to_str().context("Invalid path")?;

    rig.display.write_clipboard("unchanged")?;
    rig.palette("Copy host directory path")?;
    rig.display.type_text(path, 4)?;
    rig.accessible(&["Browse directory"])?;
    rig.display.keys(&["Return"])?;
    rig.accessible(&["Copy this folder path"])?;
    rig.display.keys(&["Return"])?;
    rig.display.expect_clipboard(path)?;

    rig.cmd("save_arg() { printf '%s' \"$#:$1\" > \"$HOME/args\"; }")?;

    for action in ["Insert host path", "Recent host paths"] {
        rig.display.type_text("save_arg ", 5)?;
        rig.palette(action)?;

        if action == "Insert host path" {
            rig.cmd(path)?;
        }

        rig.display.type_text("release", 5)?;
        let label = if action == "Insert host path" {
            "release $(exit 1).txt"
        } else {
            file.to_str().context("Invalid file path")?
        };
        rig.accessible(&[label])?;
        rig.display.keys(&["Return", "Return"])?;

        let saved = rig.path("args");
        let value = fixture::nonempty(&saved, "the shell received the file path")?;
        ensure!(
            value == format!("1:{}", file.display()),
            "{action} sent {value:?}"
        );
        fs::remove_file(saved)?;
    }

    rig.expect_shell(pid, "the original remote shell")?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_getting_started_reviews_the_local_files_before_installing() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let codex = rig.path(".codex");
    fs::create_dir(&codex)?;
    for (name, dir) in [
        ("CODEX_HOME", ".codex"),
        ("CLAUDE_CONFIG_DIR", ".claude"),
        ("PI_CODING_AGENT_DIR", ".pi/agent"),
    ] {
        let target = rig.path(dir);
        fixture::set(&mut rig.display.env, name, target);
    }
    let (_app, _) = rig.open(&[])?;
    let pid = rig.shell_pid("initial shell")?;
    let hooks = codex.join("hooks.json");
    let guide = rig.path(".agents/skills/kade/SKILL.md");
    let preview = || -> Result<()> {
        rig.palette("Getting started")?;
        rig.cmd("Coding agents")?;
        rig.accessible(&["Install coding agent files"])?;
        rig.accessible(&["Copy setup check"])?;
        ensure!(!hooks.exists() && !guide.exists(), "Preview wrote files");
        Ok(())
    };
    preview()?;
    rig.cmd("Copy setup check")?;
    rig.display.expect_clipboard("kade skill setup --dry-run")?;
    preview()?;
    rig.cmd("Install coding agent files")?;
    rig.accessible(&["Installed. Review the Kade hook in Codex with /hooks."])?;
    ensure!(guide.is_file() && hooks.is_file(), "Missing agent files");
    ensure!(fs::read_to_string(hooks)?.contains("kade skill hook codex"));
    rig.expect_shell(pid, "original shell after setup")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_sidebar_filter() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let first = rig.shell_pid("initial shell")?;

    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("second shell")?;
    ensure!(first != second);

    rig.palette("Rename tab")?;
    rig.cmd("Cobalt")?;
    fixture::wait("both tabs are visible", WAIT, || {
        rig.sidebar_tabs::<2>(window, 1)
    })?;

    rig.display.keys(&["alt+s"])?;
    rig.palette("Filter sidebar")?;
    rig.cmd("cobal")?;
    fixture::wait("one matching tab after Enter", WAIT, || {
        rig.sidebar_tabs::<1>(window, 0)
    })?;
    rig.expect_shell(second, "input after filtering")?;

    rig.palette("Filter sidebar")?;
    rig.display.keys(&["t"])?;
    rig.display.move_pointer(window, 580, 320)?;
    rig.display.click()?;
    rig.expect_shell(second, "clicking the terminal ends filter editing")?;
    fixture::wait("the sidebar keeps the filter after the click", WAIT, || {
        rig.sidebar_tabs::<1>(window, 0)
    })?;

    rig.palette("Filter sidebar")?;
    rig.display.keys(&["Escape"])?;
    fixture::wait("Escape restores all tabs", WAIT, || {
        rig.sidebar_tabs::<2>(window, 1)
    })?;

    rig.display.keys(&["alt+1"])?;
    rig.expect_shell(first, "original tab after clearing the filter")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_focus_sidebar_selects_a_pane() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    rig.wait_for_host(window, "This computer")?;
    let first = rig.shell_pid("initial shell")?;

    rig.palette("Split pane right")?;
    let second = rig.shell_pid("right pane shell")?;
    ensure!(second != first);

    rig.display.keys(&["alt+z", "alt+s"])?;
    let selected_row = || rig.has_color(window, [0x39, 0x39, 0x39], 2_000);
    fixture::until("Focus Mode shows the pane list", selected_row)?;

    rig.display.move_pointer(window, 80, 60)?;
    rig.display.click()?;
    fixture::until("selecting a pane dismisses the list", || {
        Ok(!selected_row()?)
    })?;
    rig.expect_shell(first, "left pane in Focus Mode")?;

    rig.expect_line("shown", || {
        rig.display.write_clipboard("hidden")?;
        rig.display.keys(&["alt+s"])?;
        fixture::until("the pane list opens over the terminal", selected_row)?;
        rig.display.keys(&["x", "ctrl+shift+v", "Escape"])?;
        fixture::until("Escape dismisses the pane list", || Ok(!selected_row()?))?;
        rig.cmd("shown")
    })?;

    rig.display.keys(&["alt+s", "Down", "Return"])?;
    rig.expect_shell(second, "selecting the next pane with the keyboard")?;
    rig.display.keys(&["alt+s", "Up", "Return"])?;
    rig.expect_shell(first, "selecting the previous pane with the keyboard")?;

    rig.display.keys(&["alt+z"])?;
    fixture::wait("the tab sidebar returns", WAIT, || {
        rig.sidebar_tabs::<1>(window, 0)
    })?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_shutdown_reaps_the_terminal_and_compositor() -> Result<()> {
    use nix::sys::socket::{self, sockopt};
    use std::ffi::OsStr;
    use std::os::unix::net::UnixStream;

    let rig = Rig::try_new()?;
    let ipc = UnixStream::connect(&rig.display.env[OsStr::new("SWAYSOCK")])?;
    let sway = socket::getsockopt(&ipc, sockopt::PeerCredentials)?.pid();
    drop(ipc);

    let (mut app, _) = rig.open(&[])?;
    let ids = rig.shell("processes", "$$ $PPID", "the shell and its PTY helper")?;
    let (shell, helper) = ids.trim().split_once(' ').context("Missing PTY PID")?;
    let pids = [sway, shell.parse()?, helper.parse()?];

    let output = rig.path("output");
    rig.cmd(&format!("exec cat > {}", fixture::shell_path(&output)))?;
    rig.cmd("foreground")?;
    ensure!(fixture::nonempty(&output, "cat owns the terminal")? == "foreground\n");

    app.stop()?;
    drop(rig);
    fixture::until("no test process remains", || {
        Ok(pids
            .iter()
            .all(|pid| !Path::new(&format!("/proc/{pid}")).exists()))
    })
}
