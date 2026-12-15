//! Check listener ownership and socket cleanup.

use anyhow::Result;
use kade_transport::{ExistingSocket, SocketPath, accept_retry};
use rustix::io::Errno;
use std::io::ErrorKind;
use std::os::unix::fs as unix;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;
use std::{array, fs};

#[test]
fn a_refused_connection_cannot_authorize_removing_a_new_socket() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("listener.sock");
    drop(UnixListener::bind(&path)?);
    let old = ExistingSocket::at(&path)?.unwrap();
    let probe = UnixStream::connect(&path);
    assert_eq!(
        probe.as_ref().unwrap_err().kind(),
        ErrorKind::ConnectionRefused
    );

    let staged = root.path().join("next.sock");
    let replacement = UnixListener::bind(&staged)?;
    fs::rename(staged, &path)?;
    assert_eq!(
        old.reclaim(probe).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );

    let _client = UnixStream::connect(&path)?;
    replacement.set_nonblocking(true)?;
    replacement.accept()?;

    Ok(())
}

#[test]
fn a_stale_probe_cannot_remove_a_listener_rebound_after_unlink() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("listener.sock");
    drop(UnixListener::bind(&path)?);
    let old = ExistingSocket::at(&path)?.unwrap();
    let refused = UnixStream::connect(&path);
    fs::remove_file(&path)?;
    let listener = UnixListener::bind(&path)?;

    assert_eq!(
        old.reclaim(refused).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    let _client = UnixStream::connect(&path)?;
    listener.accept()?;
    Ok(())
}

#[test]
fn lean_socket_cleanup() -> Result<()> {
    fn kind(path: &Path) -> Result<&'static str> {
        use std::os::unix::fs::FileTypeExt as _;

        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_socket() => Ok("socket"),
            Ok(meta) if meta.is_symlink() => Ok("link"),
            Ok(meta) if meta.is_file() => Ok("file"),
            Ok(_) => anyhow::bail!("Unexpected file type"),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok("absent"),
            Err(error) => Err(error.into()),
        }
    }

    let traces = include_str!("fixtures/forward.tsv");
    assert_eq!(traces.lines().count(), 10);

    for line in traces.lines() {
        let mut fields = line.split('\t');
        let [entry, first, after, last] = array::from_fn(|_| fields.next().unwrap());
        assert!(fields.next().is_none());

        let root = tempfile::tempdir()?;
        let path = root.path().join("listener.sock");
        let moved = root.path().join("old.sock");
        let old = SocketPath::bind(&path)?;
        fs::rename(&path, &moved)?;
        let new = SocketPath::bind(&path)?;

        match entry {
            "old" => fs::rename(&moved, &path)?,
            "new" => (),
            "file" => {
                fs::remove_file(&path)?;
                fs::write(&path, b"keep")?;
            }
            "link" => {
                fs::remove_file(&path)?;
                unix::symlink(&moved, &path)?;
            }
            "absent" => fs::remove_file(&path)?,
            _ => panic!("Unknown entry {entry}"),
        }

        let (first, second) = match first {
            "1" => (old, new),
            "2" => (new, old),
            _ => panic!("Unknown owner {first}"),
        };

        drop(first);
        assert_eq!(kind(&path)?, after, "{line}");
        drop(second);
        assert_eq!(kind(&path)?, last, "{line}");
    }

    Ok(())
}

#[test]
fn only_transient_accept_errors_keep_a_listener_alive() {
    for kind in [ErrorKind::Interrupted, ErrorKind::ConnectionAborted] {
        assert_eq!(accept_retry(&kind.into()), Some(Duration::ZERO));
    }
    for error in [Errno::MFILE, Errno::NFILE] {
        assert!(
            accept_retry(&error.into()).is_some_and(|delay| !delay.is_zero()),
            "{error}"
        );
    }
    for kind in [ErrorKind::PermissionDenied, ErrorKind::InvalidInput] {
        assert_eq!(accept_retry(&kind.into()), None);
    }
}
