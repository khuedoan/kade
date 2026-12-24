use super::native::{open_urls, pasteboard_folder};
use super::{Destination, Host, OpenFolder, OpenRequest};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::BootId;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::ProtocolPolicy;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSURL};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, io, slice, thread};

fn file_url(path: &Path) -> Result<String> {
    NSURL::from_file_path(path)
        .and_then(|url| url.absoluteString())
        .map(|url| url.to_string())
        .context("Test path must make a file URL")
}

#[test]
fn dock_accepts_one_local_file_url_without_interpreting_the_path() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("dữ liệu #1 $(printf injected)");
    fs::create_dir(&folder)?;
    let url = file_url(&folder)?;

    let request = open_urls(slice::from_ref(&url))?;
    assert!(matches!(request.destination, Destination::Tab));
    assert_eq!(
        fs::canonicalize(request.directory.into_path())?,
        folder.canonicalize()?
    );

    assert!(open_urls(&[]).is_err());
    assert!(open_urls(&[url.clone(), url]).is_err());
    for invalid in [
        "https://localhost/tmp",
        "file://other.example/tmp",
        "file://user@localhost/tmp",
        "file://localhost:123/tmp",
        "file:///tmp?command=echo",
        "file:///tmp#fragment",
        "file:///tmp/%00bad",
        "file:relative",
        "relative",
        "/tmp",
    ] {
        assert!(open_urls(&[invalid.into()]).is_err(), "{invalid}");
    }
    Ok(())
}

#[test]
fn native_open_requests_keep_links_and_folder_launches_separate() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = file_url(root.path())?;
    let link = String::from("kade://diagnostics");
    assert!(
        matches!(
            OpenRequest::from_urls(slice::from_ref(&link))?,
            OpenRequest::Link(_)
        ),
        "diagnostics link"
    );
    let session = String::from(concat!(
        "kade://session/local/00000000000000000000000000000001/",
        "00000000000000000000000000000002"
    ));
    assert!(matches!(
        OpenRequest::from_urls(slice::from_ref(&session))?,
        OpenRequest::Link(super::Link::Session(_))
    ));
    assert!(
        matches!(
            OpenRequest::from_urls(slice::from_ref(&folder))?,
            OpenRequest::Folder(_)
        ),
        "local folder"
    );
    assert!(OpenRequest::from_urls(&[link.clone(), session]).is_err());
    assert!(
        OpenRequest::from_urls(&[link, folder]).is_err(),
        "mixed list"
    );
    assert!(
        OpenRequest::from_urls(&["kade://connect".into()]).is_err(),
        "connection link"
    );
    Ok(())
}

fn write_board(board: &NSPasteboard, urls: &[&NSURL]) -> Result<()> {
    let objects: Vec<_> = urls
        .iter()
        .map(|url| ProtocolObject::<dyn NSPasteboardWriting>::from_ref(*url))
        .collect();
    board.clearContents();
    ensure!(
        board.writeObjects(&NSArray::from_slice(&objects)),
        "Test pasteboard unavailable"
    );
    Ok(())
}

#[test]
fn finder_services_require_one_folder_url() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("Finder folder");
    fs::create_dir(&folder)?;
    let url = NSURL::from_file_path(&folder).context("Test folder URL")?;
    let second = NSURL::from_file_path(root.path()).context("Second test folder URL")?;
    let board = NSPasteboard::pasteboardWithUniqueName();
    assert!(pasteboard_folder(&board, Destination::Tab).is_err());

    write_board(&board, &[&url])?;
    for destination in [Destination::Tab, Destination::Session] {
        let request = pasteboard_folder(&board, destination)?;
        assert_eq!(Path::new(&request.directory.into_path()), folder);
        assert_eq!(
            matches!(request.destination, Destination::Session),
            matches!(destination, Destination::Session)
        );
    }

    write_board(&board, &[&url, &second])?;
    assert!(pasteboard_folder(&board, Destination::Tab).is_err());
    assert!(pasteboard_folder(&board, Destination::Session).is_err());
    board.clearContents();
    Ok(())
}

struct PrivateServer(Child);

impl Drop for PrivateServer {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

fn private_host(root: &Path) -> Result<(PrivateServer, Host)> {
    let cli = env::var_os("KADE_MAC_FOLDER_CLI")
        .context("Set KADE_MAC_FOLDER_CLI to a private copy of the matching CLI")?;
    let shell = root.join("test-shell");
    fs::write(
        &shell,
        "#!/bin/sh\nprintf '%s\\t%s\\n' \"$KADE_BLOCK\" \"$(pwd -P)\" >> \"$HOME/started\"\nexec /bin/sh\n",
    )?;
    fs::set_permissions(&shell, fs::Permissions::from_mode(0o700))?;

    let socket = root.join("tty.sock");
    let mut server = PrivateServer(
        Command::new(cli)
            .args(["host", "--bare"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root)
            .env("XDG_DATA_HOME", root)
            .env("XDG_STATE_HOME", root)
            .env("SHELL", shell)
            .env("KADE_RESUME", "0")
            .env("KADE_SOCKET", &socket)
            .env("KADE_IDENTITY_FILE", root.join("device.key"))
            .current_dir(root)
            .stdin(Stdio::null())
            .spawn()?,
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while UnixStream::connect(&socket).is_err() {
        ensure!(server.0.try_wait()?.is_none(), "The private host exited");
        ensure!(Instant::now() < deadline, "The private host did not start");
        thread::sleep(Duration::from_millis(10));
    }
    Ok((
        server,
        Host::local(root.to_owned(), || {
            unreachable!("the private host is running")
        }),
    ))
}

fn snapshot(host: &Host) -> Result<WorkspaceSnapshot> {
    Ok(host.catalog_feed(ProtocolPolicy::Exact)?.first)
}

fn service_folder(path: &Path, destination: Destination) -> Result<OpenFolder> {
    let url = NSURL::from_file_path(path).context("Test file URL")?;
    let board = NSPasteboard::pasteboardWithUniqueName();
    write_board(&board, &[&url])?;
    let request = pasteboard_folder(&board, destination);
    board.clearContents();
    request
}

#[test]
#[ignore = "requires a matching CLI via KADE_MAC_FOLDER_CLI"]
fn folder_launches_start_shells_in_the_exact_directory_and_session() -> Result<()> {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(Path::new("/tmp").canonicalize()?)?;
    let folder = root.path().join("dữ liệu #1 $(touch injected)");
    fs::create_dir(&folder)?;
    let file = root.path().join("regular file");
    fs::write(&file, "")?;
    let (_server, host) = private_host(root.path())?;
    let empty = snapshot(&host)?;
    assert_eq!(empty.windows, []);

    let dock = open_urls(&[file_url(&folder)?])?.launch(&host, None)?;
    let first = snapshot(&host)?;
    assert_eq!(first.windows.len(), 1);
    assert_eq!(first.windows[0].id, dock.id);
    assert_eq!(first.windows[0].session, None);

    let named = service_folder(&folder, Destination::Session)?.launch(&host, None)?;
    let second = snapshot(&host)?;
    let [session] = second.catalog.sessions.as_slice() else {
        anyhow::bail!("Expected one session");
    };
    let shell = second
        .windows
        .iter()
        .find(|tab| tab.id == named.id)
        .context("New session tab")?;
    assert_eq!(shell.session, Some(session.id));

    let target = Some((second.catalog.version.epoch, Some(session.id)));
    let tab = service_folder(&folder, Destination::Tab)?.launch(&host, target)?;
    let third = snapshot(&host)?;
    assert_eq!(third.windows.len(), 3);
    assert_eq!(third.catalog.sessions.len(), 1);
    let shell = third
        .windows
        .iter()
        .find(|entry| entry.id == tab.id)
        .context("New tab")?;
    assert_eq!(shell.session, Some(session.id));
    let launched = third
        .windows
        .iter()
        .map(|window| window.focus.focused_block_id.to_string())
        .collect::<Vec<_>>();

    for bad in [&file, &root.path().join("missing")] {
        assert!(
            service_folder(bad, Destination::Tab)?
                .launch(&host, target)
                .is_err()
        );
        assert!(
            service_folder(bad, Destination::Session)?
                .launch(&host, target)
                .is_err()
        );
    }
    let stale = BootId(uuid::Uuid::new_v4().as_u128().try_into()?);
    assert!(
        service_folder(&folder, Destination::Tab)?
            .launch(&host, Some((stale, Some(session.id))))
            .is_err()
    );
    let another_socket = Host::directory(root.path())?;
    assert!(
        service_folder(&folder, Destination::Session)?
            .launch(&another_socket, None)
            .is_err()
    );
    assert_eq!(snapshot(&host)?.catalog.version, third.catalog.version);

    let deadline = Instant::now() + Duration::from_secs(5);
    let started = loop {
        let started = fs::read_to_string(root.path().join("started")).unwrap_or_default();
        if started.lines().count() >= empty.catalog.terminals.len() + launched.len() {
            break started;
        }
        ensure!(Instant::now() < deadline, "The shells did not start");
        thread::sleep(Duration::from_millis(10));
    };
    let expected = folder.canonicalize()?;
    for block in launched {
        let paths = started
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter_map(|(id, path)| (id == block).then_some(path))
            .map(fs::canonicalize)
            .collect::<io::Result<Vec<_>>>()?;
        assert_eq!(paths.as_slice(), slice::from_ref(&expected));
    }
    assert!(!root.path().join("injected").exists());
    assert!(!folder.join("injected").exists());
    Ok(())
}
