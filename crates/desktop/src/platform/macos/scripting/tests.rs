use super::request::{Change, FolderArgument, Request};
use super::{Value, select_machine};
use anyhow::{Context as _, Result, bail};
use kade_client::host::Host;
use objc2_foundation::{NSDictionary, NSObject, NSString, NSURL, ns_string};
use std::fs;

fn text(value: &str) -> Value {
    NSString::from_str(value).into_super().into_super()
}

#[test]
fn apple_script_folder_accepts_local_files_and_posix_text() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Host::directory(root.path())?;
    let folder = root.path().join("Project dữ liệu #1");
    fs::create_dir(&folder)?;
    let path = folder.to_str().context("Test folder must be UTF-8")?;
    let url = NSURL::from_file_path(&folder).context("Test file URL")?;
    let localhost = url
        .absoluteString()
        .context("Test file URL text")?
        .to_string()
        .replacen("file:///", "file://localhost/", 1);
    let localhost =
        NSURL::URLWithString(&NSString::from_str(&localhost)).context("Test localhost file URL")?;
    for url in [url, localhost] {
        let path = FolderArgument::try_from(url.into_super().into_super())?.into_path(&host)?;
        assert_eq!(fs::canonicalize(path)?, folder.canonicalize()?);
    }
    assert_eq!(
        FolderArgument::try_from(text(path))?.into_path(&host)?,
        path
    );
    FolderArgument::try_from(text("relative"))?
        .into_path(&host)
        .expect_err("relative local path");
    FolderArgument::try_from(text("/tmp/a\0b"))?
        .into_path(&host)
        .expect_err("NUL in the local path");
    Ok(())
}

#[test]
fn apple_script_file_urls_reject_nonlocal_components() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Host::directory(root.path())?;
    for text in [
        "https://localhost/tmp",
        "file://other.example/tmp",
        "file://user@localhost/tmp",
        "file://:secret@localhost/tmp",
        "file://localhost:123/tmp",
        "file:///tmp?command=echo",
        "file:///tmp#fragment",
        "file:///tmp/%00bad",
        "file:relative",
    ] {
        let url = NSURL::URLWithString(&NSString::from_str(text)).context("Test file URL")?;
        let folder = FolderArgument::try_from(url.into_super().into_super())?;
        assert!(folder.into_path(&host).is_err(), "{text}");
    }
    Ok(())
}

#[test]
fn apple_script_uses_the_supplied_machine_session_and_folder() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Host::directory(root.path())?;
    let folder = root.path().join("Test folder");
    let expected_path = folder.to_str().context("Test folder must be UTF-8")?;
    let args = NSDictionary::from_retained_objects(
        &[
            ns_string!("machine"),
            ns_string!("session"),
            ns_string!("folder"),
        ],
        &[text(host.identity()), text("Build"), text(expected_path)],
    );

    let request = Request::decode(u32::from_be_bytes(*b"RunC"), Some(text("pwd")), Some(&args))?;
    let Request::Change {
        machine: Some(machine),
        command:
            Change::RunCommand {
                session: Some(session),
                folder: Some(folder),
                command,
            },
    } = request
    else {
        bail!("Expected a command for the named machine and session");
    };
    assert_eq!(machine, host.identity());
    assert_eq!(session, "Build");
    assert_eq!(folder.into_path(&host)?, expected_path);
    assert_eq!(command, "pwd");

    let list = Request::decode(u32::from_be_bytes(*b"Sess"), None, Some(&args))?;
    assert!(matches!(list, Request::ListSessions(Some(id)) if id == host.identity()));
    Ok(())
}

#[test]
fn apple_script_rejects_unknown_commands_and_invalid_arguments() {
    let code = |code: &[u8; 4]| u32::from_be_bytes(*code);
    assert!(Request::decode(code(b"Nope"), None, None).is_err());
    assert!(Request::decode(code(b"RunC"), None, None).is_err());
    assert!(Request::decode(code(b"Show"), Some(NSObject::new().into_super()), None).is_err());

    let args = NSDictionary::from_retained_objects(
        &[ns_string!("folder")],
        &[NSObject::new().into_super()],
    );
    assert!(Request::decode(code(b"NewS"), None, Some(&args)).is_err());
    let args = NSDictionary::from_retained_objects(
        &[ns_string!("machine")],
        &[NSObject::new().into_super()],
    );
    assert!(Request::decode(code(b"Sess"), None, Some(&args)).is_err());
}

#[test]
fn apple_script_machine_ids_require_one_exact_match() -> Result<()> {
    let machines = [("local", 1), ("iroh:one", 2), ("iroh:two", 3)];
    assert_eq!(select_machine(machines.into_iter(), "iroh:two")?, 3);
    select_machine(machines.into_iter(), "two").expect_err("partial machine ID");
    select_machine(machines.into_iter(), "iroh:old").expect_err("unknown machine ID");
    select_machine([("iroh:two", 3), ("iroh:two", 4)].into_iter(), "iroh:two")
        .expect_err("duplicate machine ID");
    Ok(())
}
