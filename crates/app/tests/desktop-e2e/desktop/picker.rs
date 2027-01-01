use super::services::Services;
use super::upload::{check_project, create_project};
use super::{ACCENT, Rig};
use crate::fixture;
use anyhow::{Result, ensure};
use std::fs;
use std::path::PathBuf;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_system_file_picker() -> Result<()> {
    use anyhow::Context as _;

    let mut rig = Rig::with_host()?;
    let _services = Services::start(&mut rig)?;
    let (_publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    rig.attached_shell()?;
    let input = rig.record_input()?;
    let pid = rig.shell_pid("initial shell")?;

    let selection = rig.path("selection");
    let log = rig.path("chooser");
    let folder = rig.path("user's files");
    let file = folder.join("a b.dat");
    let _socket = create_project(&folder)?;
    fs::write(&file, b"file contents\0\xff")?;

    fs::write(&selection, "")?;
    rig.palette("Insert file")?;
    fixture::until("the system picker received a file request", || {
        Ok(log.exists())
    })?;
    rig.expect_shell(pid, "input after cancel")?;
    ensure!(super::collect_files(&rig.session_dir(), "dat")?.is_empty());

    for (command, path, kind) in [
        ("Insert file", &file, "file"),
        ("Insert folder", &folder, "folder"),
    ] {
        let received = rig.path(kind);
        let line = format!("printf %s > {} ", fixture::shell_path(&received));
        rig.display.type_text(&line, 3)?;
        fs::write(&selection, path.as_os_str().as_encoded_bytes())?;
        rig.palette(command)?;

        if kind == "folder" {
            fixture::until("folder upload needs confirmation", || {
                rig.has_color(window, ACCENT, 1500)
            })?;
            ensure!(super::collect_files(&rig.session_dir(), "txt")?.is_empty());
            rig.display.keys(&["ctrl+Return"])?;
        }

        fixture::until("the shell receives the complete remote path", || {
            let suffix = if kind == "file" { "a b.dat'" } else { "files'" };
            Ok(fs::read_to_string(&input)?.ends_with(suffix))
        })
        .with_context(|| format!("After {command}, input {:?}", fs::read_to_string(&input)))?;
        ensure!(!received.exists(), "The picker sent Enter");

        rig.display.keys(&["Return"])?;
        let inserted = PathBuf::from(fixture::nonempty(
            &received,
            "the shell reads the host path",
        )?);
        ensure!(
            inserted.starts_with(rig.session_dir()),
            "The path was local. Got {inserted:?}"
        );

        let uploaded = if kind == "folder" {
            check_project(&inserted)?;
            inserted.join("a b.dat")
        } else {
            inserted
        };
        ensure!(fs::read(uploaded)? == fs::read(&file)?);
    }

    let copy = rig.path("downloaded.dat");
    fs::write(&selection, copy.as_os_str().as_encoded_bytes())?;
    rig.palette("Download file")?;
    rig.cmd(&file.display().to_string())?;
    fixture::until("the saved file matches the host bytes", || {
        Ok(copy.exists() && fs::read(&copy)? == fs::read(&file)?)
    })?;

    let saved = rig.path("downloaded project");
    fs::write(&selection, saved.as_os_str().as_encoded_bytes())?;
    rig.palette("Download file")?;
    rig.cmd(&folder.display().to_string())?;
    fixture::until("the saved folder contains the link", || {
        saved.join("latest").try_exists().map_err(Into::into)
    })?;
    check_project(&saved)?;

    let dialogs = fs::read_to_string(&log)?;
    ensure!(
        dialogs.lines().map(str::trim).eq([
            "file",
            "file",
            "folder",
            "save a b.dat",
            "save user's files"
        ]),
        "Unexpected portal requests {dialogs:?}"
    );
    rig.expect_shell(pid, "input after saving")?;

    Ok(())
}
