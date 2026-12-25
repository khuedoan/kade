use super::services::Services;
use super::{ACCENT, PaneShell, Rig};
use crate::fixture::{self, Process};
use crate::mesh;
use crate::wayland::Rect;
use anyhow::{Result, bail, ensure};
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::fs::{self as unix, PermissionsExt as _};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{io, thread};

fn uploaded_file(rig: &Rig, extension: &str) -> Result<PathBuf> {
    let files = super::collect_files(&rig.session_dir(), extension)?;
    let [file] = files.as_slice() else {
        bail!("Expected one uploaded .{extension} file, got {files:?}");
    };
    Ok(file.clone())
}

fn prepare_drop(rig: &Rig, window: u64) -> Result<PathBuf> {
    let result = rig.path("dropped");
    rig.cmd(&format!(
        r#"save_drop() {{ test "$#" = 1 && printf '%s' "$1" > {}; }} && printf '\033[48;2;12;207;123m          \033[0m\n'"#,
        fixture::shell_path(&result)
    ))?;
    fixture::until("shell displays the marker after defining save_drop", || {
        rig.has_color(window, [12, 207, 123], 500)
    })?;

    rig.display.type_text("save_drop ", 4)?;
    Ok(result)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_file_drop() -> Result<()> {
    for remote in [false, true] {
        let mut rig = Rig::try_new()?;
        let publisher = if remote {
            rig.start_host(None)?;
            Some(rig.publish(&[])?)
        } else {
            None
        };

        let args = publisher
            .as_ref()
            .map(|(_, ticket)| ["--iroh", ticket.trim()]);
        let (_app, window) = rig.open(args.as_ref().map_or(&[], |a| a.as_slice()))?;
        rig.display.resize(window, 840, 600)?;
        rig.attached_shell()?;

        let source = rig.path("test's file.txt");
        fs::write(&source, b"exact\0bytes")?;
        let result = prepare_drop(&rig, window)?;

        let drop_file = || -> Result<()> {
            drag(&rig, window, &source)?;
            rig.display.focus(window)?;

            if remote {
                fixture::until("upload confirmation", || {
                    rig.has_color(window, ACCENT, 1500)
                })?;
            }

            Ok(())
        };

        drop_file()?;
        if remote {
            rig.display.keys(&["Escape"])?;
            fixture::until("upload confirmation dismissed", || {
                Ok(!rig.has_color(window, ACCENT, 1500)?)
            })?;
            ensure!(super::collect_files(&rig.session_dir(), "txt")?.is_empty());

            drop_file()?;
            ensure!(!rig.cli(&["capture", "main"])?.contains("file.txt"));
            rig.display.keys(&["ctrl+Return"])?;
            fixture::until("confirmed drop reaches the remote shell", || {
                Ok(rig
                    .cli(&["capture", "main"])?
                    .replace('\n', "")
                    .contains("file.txt"))
            })?;
        }

        ensure!(!result.exists(), "a drop must not submit the command");
        rig.display.keys(&["Return"])?;
        let inserted = PathBuf::from(fixture::nonempty(&result, "shell parses the dropped path")?);

        if remote {
            ensure!(uploaded_file(&rig, "txt")? == inserted);
        } else {
            ensure!(inserted == source);
        }
        ensure!(fs::read(inserted)? == b"exact\0bytes");

        if let Some((publisher, _)) = publisher {
            cancel_upload(&rig, window, &publisher)?;
        }
    }

    Ok(())
}

pub(super) fn create_project(folder: &Path) -> Result<UnixListener> {
    fs::create_dir(folder)?;
    fs::create_dir(folder.join("nested"))?;
    fs::write(folder.join("nested/note.txt"), b"with folder")?;
    let script = folder.join("run.sh");
    fs::write(&script, b"#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(script, fs::Permissions::from_mode(0o700))?;
    unix::symlink("nested/note.txt", folder.join("latest"))?;
    Ok(UnixListener::bind(folder.join("agent.sock"))?)
}

pub(super) fn check_project(path: &Path) -> Result<()> {
    ensure!(fs::read_link(path.join("latest"))? == Path::new("nested/note.txt"));
    ensure!(fs::read(path.join("latest"))? == b"with folder");
    let script = path.join("run.sh");
    ensure!(fs::read(&script)? == b"#!/bin/sh\nexit 0\n");
    ensure!(script.metadata()?.permissions().mode() & 0o100 != 0);
    ensure!(!path.join("agent.sock").try_exists()?);
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_folder_drop() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    rig.display.resize(window, 840, 600)?;
    rig.attached_shell()?;
    let input = rig.record_input()?;
    let received = prepare_drop(&rig, window)?;
    let folder = rig.path("example project");
    let _socket = create_project(&folder)?;

    drag(&rig, window, &folder)?;
    rig.display.focus(window)?;
    fixture::until("the dropped folder needs confirmation", || {
        rig.has_color(window, ACCENT, 1500)
    })?;
    ensure!(super::collect_files(&rig.session_dir(), "txt")?.is_empty());
    rig.display.keys(&["ctrl+Return"])?;
    fixture::until("the quoted folder path reaches the shell", || {
        Ok(fs::read_to_string(&input)?.ends_with("example project'"))
    })?;
    ensure!(
        !received.exists(),
        "a folder drop must not submit the command"
    );

    rig.display.keys(&["Return"])?;
    let inserted = PathBuf::from(fixture::nonempty(
        &received,
        "the shell receives one argument",
    )?);
    ensure!(inserted.starts_with(rig.session_dir()));
    check_project(&inserted)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_copy_growing_file() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = Services::start(&mut rig)?;
    let (_publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    rig.display.resize(window, 840, 600)?;
    rig.attached_shell()?;
    let input = rig.record_input()?;
    let received = prepare_drop(&rig, window)?;
    let source = rig.path("live.log");
    let mut expected = vec![b'x'; 32 * 1024 * 1024];
    fs::write(&source, &expected)?;
    let mut writer = File::options().append(true).open(&source)?;

    drag(&rig, window, &source)?;
    rig.display.focus(window)?;
    fixture::until("log upload needs confirmation", || {
        rig.has_color(window, ACCENT, 1500)
    })?;
    rig.display.keys(&["ctrl+Return"])?;
    wait_for_transfer(&rig.session_dir())?;
    writer.write_all(b"first append\n")?;
    fixture::until("the shell receives the uploaded path", || {
        Ok(fs::read_to_string(&input)?.contains("live.log"))
    })?;
    ensure!(!received.exists());
    rig.display.keys(&["Return"])?;
    let uploaded = PathBuf::from(fixture::nonempty(
        &received,
        "shell reads the uploaded path",
    )?);
    ensure!(uploaded.starts_with(rig.session_dir()));
    ensure!(fs::read(uploaded)? == expected);

    expected.extend_from_slice(b"first append\n");
    let copy = rig.path("downloaded.log");
    fs::write(rig.path("selection"), copy.as_os_str().as_encoded_bytes())?;
    rig.palette("Download file")?;
    rig.cmd(&source.display().to_string())?;
    wait_for_transfer(rig.root.path())?;
    writer.write_all(b"second append\n")?;
    fixture::until("the desktop saves the log", || {
        copy.try_exists().map_err(Into::into)
    })?;
    ensure!(fs::read(copy)? == expected);
    Ok(())
}

fn staged_bytes(parent: &Path) -> Result<Option<u64>> {
    let mut largest = None;
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(".kade-copy-")
        {
            continue;
        }
        let size = match entry.path().join("payload").metadata() {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        largest = largest.max(Some(size));
    }
    Ok(largest)
}

fn wait_for_transfer(parent: &Path) -> Result<()> {
    fixture::until("destination receives part of the file", || {
        Ok(staged_bytes(parent)?.is_some_and(|bytes| bytes >= 2 * 1024 * 1024))
    })
}

fn paste_files(rig: &Rig, window: u64, paths: &[&Path]) -> Result<()> {
    let uris = paths
        .iter()
        .map(|path| {
            url::Url::from_file_path(path)
                .expect("absolute test path")
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\r\n");

    rig.display
        .write_clipboard_bytes("text/uri-list", uris.as_bytes())?;
    rig.display.keys(&["ctrl+shift+v"])?;
    fixture::until("upload confirmation", || {
        rig.has_color(window, ACCENT, 1500)
    })
}

pub(super) fn upload_outage(rig: &Rig, args: &[&str]) -> Result<()> {
    let (_app, window) = rig.open(args)?;
    let pid = rig.attached_shell()?;

    let input = rig.path("input");
    let resume = rig.path("resume");
    rig.cmd(&format!(
        r#"until test -e {}; do sleep 0.2; done; printf '\033[48;2;207;12;123m          \033[0m\n'; IFS= read -r line; printf '%s\n' "$line" > {}"#,
        fixture::shell_path(&resume),
        fixture::shell_path(&input)
    ))?;

    let upload = |source: &Path| -> Result<()> {
        paste_files(rig, window, &[source])?;
        rig.display.keys(&["ctrl+Return"])
    };

    let archive = rig.path("interrupted.bin");
    File::create(&archive)?.set_len(64 * 1024 * 1024)?;
    upload(&archive)?;
    wait_for_transfer(&rig.session_dir())?;

    mesh::with_udp_blocked(|| {
        ensure!(
            staged_bytes(&rig.session_dir())?.is_some(),
            "upload finished before the outage"
        );
        rig.display.write_clipboard("keep clipboard")?;

        fixture::wait(
            "host discards the upload and detaches the shell",
            Duration::from_secs(45),
            || {
                ensure!(super::collect_files(&rig.session_dir(), "bin")?.is_empty());
                Ok((staged_bytes(&rig.session_dir())?.is_none()
                    && rig.viewers()?.get(&pid) == Some(&0))
                .then_some(()))
            },
        )
    })?;

    fs::write(resume, [])?;
    fixture::until("desktop displays fresh output from the same shell", || {
        Ok(rig.viewers()?.get(&pid) == Some(&1) && rig.has_color(window, [207, 12, 123], 500)?)
    })?;

    rig.cmd("after outage")?;
    ensure!(fixture::nonempty(&input, "first input after reconnect")? == "after outage\n");
    ensure!(rig.display.read_clipboard()? == "keep clipboard");
    rig.expect_shell(pid, "recovered shell")?;

    let retry = rig.path("retry.txt");
    fs::write(&retry, b"complete transfer")?;
    let result = prepare_drop(rig, window)?;
    upload(&retry)?;
    fixture::until("retry inserts the new path", || {
        Ok(rig
            .cli(&["capture", "main"])?
            .replace('\n', "")
            .contains("retry.txt"))
    })?;

    ensure!(!result.exists(), "the retry submitted the command");
    rig.display.keys(&["Return"])?;
    let inserted = PathBuf::from(fixture::nonempty(&result, "shell reads the new path")?);
    let saved = uploaded_file(rig, "txt")?;
    ensure!(
        inserted == saved,
        "Shell received {inserted:?}, host saved {saved:?}"
    );
    ensure!(fs::read(saved)? == b"complete transfer");

    ensure!(!rig.cli(&["capture", "main"])?.contains("interrupted.bin"));
    ensure!(super::collect_files(&rig.session_dir(), "bin")?.is_empty());
    ensure!(staged_bytes(&rig.session_dir())?.is_none());

    Ok(())
}

#[derive(Clone, Copy)]
enum Cancel<'pane> {
    Escape,
    Click,
    SwitchTab,
    ClosePane(&'pane str),
}

fn interrupt(rig: &Rig, window: u64, publisher: &Process, action: Cancel<'_>) -> Result<()> {
    let bar = || -> Result<bool> {
        let frame = rig.pixels(window)?;
        Ok((95..152).any(|y| {
            (520..810)
                .filter(|x| frame.get_pixel(*x, y).0 == ACCENT)
                .count()
                >= 5
        }))
    };

    rig.display.keys(&["ctrl+Return"])?;
    wait_for_transfer(&rig.session_dir())?;

    super::while_paused(publisher, || {
        rig.display.write_clipboard("keep clipboard")?;
        fixture::until("progress shows bytes sent", bar)?;
        ensure!(super::collect_files(&rig.session_dir(), "bin")?.is_empty());
        rig.cmd(&format!(
            "echo wrong > {}",
            fixture::shell_path(&rig.path("ran-during-upload"))
        ))?;

        match action {
            Cancel::Escape => {
                rig.screenshot(Some(window), "upload-progress.png")?;
                rig.display.keys(&["Escape"])?;
            }
            Cancel::Click => {
                rig.display.move_pointer(window, 802, 78)?;
                rig.display.click()?;
            }
            Cancel::SwitchTab => rig.display.keys(&["alt+1"])?,
            Cancel::ClosePane(name) => {
                rig.cli(&["send", "--submit", name, "exit"])?;
                return Ok(());
            }
        }

        fixture::until("cancel dismisses the progress bar", || Ok(!bar()?))
    })?;

    fixture::until("publisher discards the partial file", || {
        Ok(staged_bytes(&rig.session_dir())?.is_none())
    })?;
    ensure!(super::collect_files(&rig.session_dir(), "bin")?.is_empty());
    assert_eq!(rig.display.read_clipboard()?, "keep clipboard");

    Ok(())
}

fn cancel_upload(rig: &Rig, window: u64, publisher: &Process) -> Result<()> {
    let notes = rig.path("notes.md");
    let archive = rig.path("archive.bin");
    fs::write(&notes, "first file")?;
    File::create(&archive)?.set_len(64 * 1024 * 1024)?;

    paste_files(rig, window, &[&notes, &archive])?;
    interrupt(rig, window, publisher, Cancel::Escape)?;
    ensure!(
        super::collect_files(&rig.session_dir(), "md")?.is_empty(),
        "Canceling the second item left the first file on the host"
    );

    let main = rig.pane_shell("original terminal accepts input")?;
    rig.display.keys(&["alt+t"])?;
    let other = rig.pane_shell("second terminal accepts input")?;
    assert_ne!(main.terminal, other.terminal);
    assert_ne!(main.pid, other.pid);

    for action in [Cancel::Click, Cancel::SwitchTab] {
        paste_files(rig, window, &[&archive])?;
        interrupt(rig, window, publisher, action)?;
    }

    assert_eq!(rig.pane_shell("switch returns to the first shell")?, main);

    for pane in [&main.terminal, &other.terminal] {
        let screen = rig.cli(&["capture", pane])?;
        ensure!(!screen.contains("archive.bin") && !screen.contains("notes.md"));
        ensure!(
            !screen.contains("ran-during-upload"),
            "Canceled input reached {pane}"
        );
    }

    rig.display.keys(&["alt+2"])?;
    paste_files(rig, window, &[&archive])?;
    interrupt(rig, window, publisher, Cancel::ClosePane(&other.terminal))?;
    assert_eq!(rig.pane_shell("remaining shell")?, main);
    ensure!(
        !rig.path("ran-during-upload").exists(),
        "A canceled upload submitted pending keys"
    );
    ensure!(
        !rig.cli(&["capture", &main.terminal])?
            .contains("archive.bin")
    );

    finish_in_palette(rig, window, publisher, &main)
}

fn finish_in_palette(rig: &Rig, window: u64, publisher: &Process, main: &PaneShell) -> Result<()> {
    let report = rig.path("modal report.dat");
    fs::write(&report, "completed")?;
    paste_files(rig, window, &[&report])?;

    super::while_paused(publisher, || {
        rig.display.keys(&["ctrl+Return", "alt+p"])?;
        fixture::until("palette open during upload", || {
            rig.picker_has_selection(window, 70)
        })
    })?;

    fixture::until("clipboard offers the uploaded report", || {
        Ok(rig
            .display
            .read_clipboard()
            .is_ok_and(|text| text.contains("modal report.dat")))
    })?;
    let saved = uploaded_file(rig, "dat")?;
    assert_eq!(fs::read(&saved)?, b"completed");

    let quoted = kade_terminal::Emulator::quote_file_paths(&[saved.display().to_string()])?;
    rig.display.expect_clipboard(&quoted)?;
    rig.display.keys(&["Escape"])?;
    ensure!(
        !rig.cli(&["capture", &main.terminal])?
            .contains("report.dat")
    );

    Ok(())
}

fn drag(rig: &Rig, window: u64, file: &Path) -> Result<()> {
    let d = &rig.display;
    let mut sender = Process::spawn(
        d.cmd("dragon-drop")
            .env("GDK_BACKEND", "wayland")
            .arg("-x")
            .arg(file),
    )?;

    let position = format!(
        "[pid={}] floating enable, resize set 150 150, move position 10 320",
        sender.0.id()
    );
    fixture::until("file drag source is on the desktop", || {
        let reply = d.cmd("swaymsg").args(["--raw", &position]).output()?;
        Ok(reply.status.success())
    })?;

    let source = Rect {
        x: 10,
        y: 320,
        width: 150,
        height: 150,
    };
    d.move_pointer_in(source, 75, 75)?;
    thread::sleep(Duration::from_millis(150));
    d.press()?;
    d.move_pointer_in(source, 110, 75)?;
    thread::sleep(Duration::from_millis(150));

    d.move_pointer(window, 460, 230)?;
    thread::sleep(Duration::from_millis(150));
    d.move_pointer(window, 480, 240)?;
    d.release()?;

    sender.exited_cleanly()
}
