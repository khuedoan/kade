use super::Publisher;
use crate::publisher;
use anyhow::Result;
use kade_client::files::{CopyEvent, CopyOptions, FileError, LocalTargets, RemoteTarget, Transfer};
use kade_protocol::filesystem::{CopyKey, CopyLayout, TransferError, TransferLimit};
use kade_transport::iroh::Error as TransportError;
#[cfg(target_os = "macos")]
use kade_transport::iroh::publisher::ID_SOCKET;
use std::io::Write as _;
#[cfg(target_os = "macos")]
use std::os::unix::fs::FileTypeExt as _;
use std::os::unix::fs::{self as unix, PermissionsExt as _};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use std::{fs, future};
use tokio::sync::oneshot;
use tokio::time;

pub(super) fn upload_entries(directory: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        #[cfg(target_os = "macos")]
        if entry.file_name() == ID_SOCKET && entry.file_type()?.is_socket() {
            continue;
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn executable(path: &Path) -> Result<()> {
    let file = fs::File::options().write(true).open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o700))?;
    file.set_modified(UNIX_EPOCH)?;
    Ok(())
}

fn check_private_script(path: &Path) -> Result<()> {
    let metadata = fs::metadata(path)?;
    assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);
    assert_eq!(metadata.modified()?, UNIX_EPOCH);
    Ok(())
}

fn check_private_data(path: &Path) -> Result<()> {
    let metadata = fs::metadata(path)?;
    assert_eq!(metadata.permissions().mode() & 0o7777, 0o600);
    assert_ne!(metadata.modified()?, UNIX_EPOCH);
    Ok(())
}

#[tokio::test]
async fn a_named_batch_shares_two_owned_directories_until_publication() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let grant = tempfile::tempdir()?;
    let destination = grant.path().canonicalize()?;
    let mut services = publisher::Services::new(workspace.path().into());
    services.writes =
        publisher::WriteGrants::open([publisher::WriteGrant::Directory(destination.clone())])?;
    let publisher = Publisher::start(services).await?;

    let result = publisher
        .client(move |client| {
            let target = RemoteTarget::Named {
                client: &client,
                path: destination.to_str().unwrap(),
                layout: CopyLayout::Directory,
            };
            let local = tempfile::tempdir()?;
            let names = ["item-2", "payload", "item-0"];
            let files = names.map(|name| local.path().join(name));
            for (file, name) in files.iter().zip(names) {
                fs::write(file, name)?;
            }

            let batch = files.each_ref().map(|file| (file.as_path(), target));
            let mut stages = 0;
            let saved = Transfer::Upload(&batch, CopyOptions::new(false)).copy(
                |event| {
                    if matches!(event, CopyEvent::Progress { index: 2, .. }) {
                        let entries = upload_entries(&destination).unwrap();
                        for entry in &entries {
                            assert!(entry.path().join(".kade-copy-owner").is_file());
                        }
                        stages = entries.len();
                    }
                },
                || Ok(future::pending()),
            )?;

            assert_eq!(stages, 2);
            assert_eq!(saved, names.map(|name| destination.join(name)));
            assert_eq!(upload_entries(&destination)?.len(), names.len());
            for (path, name) in saved.iter().zip(names) {
                assert_eq!(fs::read(path)?, name.as_bytes());
            }
            Ok(())
        })
        .await;

    publisher.close().await?;
    result?
}

#[tokio::test]
async fn a_batch_supports_preview_and_download_without_overwrite() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let local = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(workspace.path().into())).await?;

    let result = publisher
        .client(move |client| {
            let data = [0, 128, 255, 13, 10].repeat(20_000);
            let size = data.len() as u64;

            let text = "Notes from the host. 界 e\u{301}\n".as_bytes();
            let paths = Transfer::Bytes(
                &[("preview notes.txt", text), ("sample data.bin", &data)],
                &client,
            )
            .copy(|_| {}, || Ok(future::pending()))?;
            assert_eq!(
                client.preview_file(paths[0].to_str().unwrap(), |_, _| {}, future::pending())?,
                text
            );
            check_private_data(&paths[1])?;
            executable(&paths[1])?;
            let source = paths[1].to_str().unwrap();
            let destination = local.path().join("saved data.bin");
            let download = || {
                Transfer::Download(
                    &client,
                    LocalTargets::new(&[(source, &destination)]),
                    CopyOptions::new(false),
                )
                .copy(|_| {}, || Ok(future::pending()))
            };
            download()?;
            assert_eq!(fs::read(&destination)?, data);
            check_private_data(&destination)?;
            download().unwrap_err();
            assert_eq!(fs::read(&destination)?, data);

            executable(&destination)?;
            let mut progress = Vec::new();
            let uploaded = Transfer::Upload(
                &[(&destination, RemoteTarget::Private(&client))],
                CopyOptions::new(false),
            )
            .copy(
                |event| {
                    if let CopyEvent::Progress { done, total, .. } = event {
                        progress.push((done, total));
                    }
                },
                || Ok(future::pending()),
            )?;
            assert!(progress.len() > 1);
            assert!(progress.windows(2).all(|pair| pair[0].0 < pair[1].0));
            assert!(progress.iter().all(|(_, total)| *total == size));
            assert_eq!(progress.last(), Some(&(size, size)));
            check_private_data(&uploaded[0])?;

            let folder = local.path().join("build output");
            fs::create_dir_all(folder.join("reports/empty"))?;
            fs::write(folder.join("reports/result.bin"), &data)?;
            executable(&folder.join("reports/result.bin"))?;
            fs::write(folder.join(".metadata"), b"revision")?;

            let send = || {
                Transfer::Upload(
                    &[(&folder, RemoteTarget::Private(&client))],
                    CopyOptions::new(true),
                )
                .copy(|_| {}, || Ok(future::pending()))
            };
            let received = send()?.pop().unwrap();
            kade_paths::check_private_directory(received.parent().unwrap())?;
            kade_paths::check_private_directory(&received)?;
            kade_paths::check_private_directory(&received.join("reports/empty"))?;
            assert!(kade_paths::open_private(&received.join("reports/result.bin"))?.is_some());
            check_private_script(&received.join("reports/result.bin"))?;
            assert_eq!(
                fs::metadata(received.join(".metadata"))?
                    .permissions()
                    .mode()
                    & 0o7777,
                0o600
            );
            assert_eq!(fs::read(received.join("reports/result.bin"))?, data);
            assert_eq!(fs::read(received.join(".metadata"))?, b"revision");

            unix::symlink(&destination, folder.join("unrelated"))?;
            Transfer::Upload(
                &[(&folder.join("unrelated"), RemoteTarget::Private(&client))],
                CopyOptions::new(true),
            )
            .copy(|_| {}, || Ok(future::pending()))
            .unwrap_err();
            send().unwrap_err();
            assert_eq!(fs::read(&uploaded[0])?, data);

            Ok(())
        })
        .await;

    publisher.close().await?;
    result?
}
