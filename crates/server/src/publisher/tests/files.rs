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

fn copy_live_project(source: &Path, copy: Transfer<'_>) -> Result<PathBuf> {
    let log = source.join("build.log");
    let initial = b"compiling\n".repeat(512 * 1024);
    fs::create_dir_all(source.join(".bin"))?;
    fs::write(&log, &initial)?;
    executable(&log)?;
    let link = source.join(".bin/log");
    unix::symlink("../../outside", &link)?;
    copy.copy(|_| {}, || Ok(future::pending())).unwrap_err();
    fs::remove_file(&link)?;
    unix::symlink("../build.log", &link)?;
    let _socket = UnixListener::bind(source.join("agent.sock"))?;
    let mut edited = false;
    let paths = copy.copy(
        |event| {
            if let CopyEvent::Progress { done, total, .. } = event
                && !edited
                && done > 0
                && done < total
            {
                let mut file = fs::OpenOptions::new().append(true).open(&log).unwrap();
                file.write_all(b"finished\n").unwrap();
                fs::write(source.join("late"), b"new").unwrap();
                edited = true;
            }
        },
        || Ok(future::pending()),
    )?;
    assert!(edited);
    let [saved]: [PathBuf; 1] = paths.try_into().unwrap();
    assert_eq!(
        fs::read_link(saved.join(".bin/log"))?,
        Path::new("../build.log")
    );
    assert_eq!(fs::read(saved.join(".bin/log"))?, initial);
    check_private_script(&saved.join("build.log"))?;
    assert!(!saved.join("agent.sock").try_exists()?);
    assert!(!saved.join("late").try_exists()?);
    Ok(saved)
}

#[tokio::test]
async fn desktop_folder_upload_keeps_internal_links_and_the_measured_log() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Publisher::start(publisher::Services::new(root.path().into())).await?;
    let result = host
        .client(move |client| {
            let local = tempfile::tempdir()?;
            let source = local.path().join("src");
            let items = [(source.as_path(), RemoteTarget::Private(&client))];
            let upload = Transfer::Upload(&items, CopyOptions::new(true));
            let saved = copy_live_project(&source, upload)?;
            let second = upload.copy(|_| {}, || Ok(future::pending()))?;
            assert_ne!(saved, second[0]);
            assert_eq!(fs::read(second[0].join("late"))?, b"new");
            Ok(())
        })
        .await;
    host.close().await?;
    result??;
    assert_eq!(upload_entries(root.path())?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn desktop_folder_download_keeps_internal_links_and_the_measured_log() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Publisher::start(publisher::Services::new(root.path().into())).await?;
    let result = host
        .client(move |client| {
            let local = tempfile::tempdir()?;
            let source = root.path().join("src");
            let target = local.path().join("saved");
            let items = [(source.to_str().unwrap(), target.as_path())];
            let download =
                Transfer::Download(&client, LocalTargets::new(&items), CopyOptions::new(true));
            assert_eq!(copy_live_project(&source, download)?, target);
            download.copy(|_| {}, || Ok(future::pending())).unwrap_err();
            assert!(!target.join("late").try_exists()?);
            Ok(())
        })
        .await;
    host.close().await?;
    result?
}

#[tokio::test]
async fn desktop_folder_relay_keeps_internal_links_and_the_measured_log() -> Result<()> {
    let origin = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let first = Publisher::start(publisher::Services::new(origin.path().into())).await?;
    let second = Publisher::start(publisher::Services::new(destination.path().into())).await?;
    let address = second.host.addr();
    let key = second.key.clone();
    let result = first
        .client(move |client| {
            let peer = super::client_with_key(&address, key)?;
            let source = origin.path().join("src");
            let items = [(source.to_str().unwrap(), RemoteTarget::Private(&peer))];
            let relay = Transfer::Relay(&client, &items, CopyOptions::new(true));
            copy_live_project(&source, relay)?;
            Ok(())
        })
        .await;
    first.close().await?;
    second.close().await?;
    result??;
    assert_eq!(upload_entries(destination.path())?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn cancel_an_active_upload_without_publishing_a_partial_file() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let directory = workspace.path().to_owned();
    let publisher = Publisher::start(publisher::Services::new(directory.clone())).await?;

    let result = publisher
        .client(move |client| {
            let (stop, canceled) = oneshot::channel();
            let mut stop = Some(stop);
            let mut staged = false;
            let data = vec![42; 16 * 1024 * 1024];

            let result = Transfer::Bytes(&[("incomplete.png", &data)], &client).copy(
                |event| {
                    let CopyEvent::Progress {
                        done: sent, total, ..
                    } = event
                    else {
                        return;
                    };
                    for entry in upload_entries(&directory).expect("workspace") {
                        assert!(!entry.path().join("incomplete.png").exists());

                        if entry.metadata().expect("staging file").len() > 0 && !staged {
                            assert!(sent < total);
                            staged = true;
                            stop.take()
                                .expect("cancel once")
                                .send(())
                                .expect("active upload");
                        }
                    }
                },
                || {
                    Ok(async {
                        canceled.await.expect("upload cancellation request");
                    })
                },
            );

            assert!(staged);
            assert_eq!(result.expect_err("canceled").to_string(), "Upload canceled");

            let next = Transfer::Bytes(&[("retry.png", b"complete")], &client)
                .copy(|_| {}, || Ok(future::pending()))?;
            assert_eq!(fs::read(&next[0])?, b"complete");

            Ok(())
        })
        .await;
    result??;

    time::timeout(Duration::from_secs(5), async {
        while upload_entries(workspace.path())?.len() != 1 {
            time::sleep(Duration::from_millis(10)).await;
        }

        Ok::<_, anyhow::Error>(())
    })
    .await??;

    publisher.close().await?;
    Ok(())
}

#[tokio::test]
async fn packing_and_unpacking_accept_the_same_depth_limit() -> Result<()> {
    use kade_paths::transfer::MAX_DEPTH;
    let root = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(root.path().to_owned())).await?;
    let result = publisher
        .client(move |client| {
            let input = root.path().join("input");
            let parent = PathBuf::from("project/".repeat(MAX_DEPTH - 1));
            let leaf = parent.join("file");
            fs::create_dir_all(input.join(&parent))?;
            fs::write(input.join(&leaf), b"contents")?;
            let upload = || {
                Transfer::Upload(
                    &[(&input, RemoteTarget::Private(&client))],
                    CopyOptions::new(true),
                )
                .copy(|_| {}, || Ok(future::pending()))
            };
            let output = upload()?.pop().unwrap();
            assert_eq!(fs::read(output.join(&leaf))?, b"contents");

            let nested = input.join(parent).join("deeper");
            fs::create_dir(&nested)?;
            fs::write(nested.join("file"), b"too deep")?;
            let error = upload().unwrap_err();
            assert!(error.to_string().contains("deeper/file"));
            assert!(error.to_string().ends_with("Invalid folder depth"));
            Ok(())
        })
        .await;
    publisher.close().await?;
    result?
}

#[tokio::test]
async fn relay_a_directory_to_an_independent_host_and_download_it_without_overwrite() -> Result<()>
{
    let origin = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let a = Publisher::start(publisher::Services::new(origin.path().into())).await?;
    let b = Publisher::start(publisher::Services::new(destination.path().into())).await?;
    let b_address = b.host.addr();
    let b_key = b.key.clone();

    let result = a
        .client(move |first| {
            let second = super::client_with_key(&b_address, b_key)?;
            let data = b"kade".repeat(300_000);
            let source = origin.path().join("Release notes");
            fs::create_dir_all(source.join("logs/empty"))?;
            fs::write(source.join("logs/report.bin"), &data)?;
            fs::write(source.join(".env.example"), b"example")?;

            let relay = (source.to_str().unwrap(), RemoteTarget::Private(&second));
            let send = |recursive| {
                Transfer::Relay(&first, &[relay], CopyOptions::new(recursive))
                    .copy(|_| {}, || Ok(future::pending()))
            };
            send(false).unwrap_err();
            assert_eq!(upload_entries(destination.path())?.len(), 0);
            let saved = send(true)?.pop().unwrap();
            assert!(saved.starts_with(destination.path()));
            assert_eq!(fs::read(saved.join("logs/report.bin"))?, data);
            assert_eq!(upload_entries(origin.path())?.len(), 1);

            let downloads = tempfile::tempdir()?;
            let local = downloads.path().join("test");
            let download_items = [(saved.to_str().unwrap(), local.as_path())];
            let copy = Transfer::Download(
                &second,
                LocalTargets::new(&download_items),
                CopyOptions::new(true),
            );
            let (tx, rx) = oneshot::channel();
            let mut tx = Some(tx);
            let error = copy
                .copy(
                    |event| {
                        if !matches!(event, CopyEvent::Progress { .. }) {
                            return;
                        }
                        if let Some(stop) = tx.take() {
                            stop.send(()).unwrap();
                        }
                    },
                    || {
                        Ok(async {
                            rx.await.unwrap();
                        })
                    },
                )
                .unwrap_err();
            assert_eq!(error.to_string(), "Download canceled");
            assert_eq!(fs::read_dir(downloads.path())?.count(), 0);

            let mut created = false;
            copy.copy(
                |event| {
                    if !matches!(event, CopyEvent::Progress { .. }) {
                        return;
                    }
                    if !created {
                        fs::create_dir(&local).unwrap();
                        created = true;
                    }
                },
                || Ok(future::pending()),
            )
            .unwrap_err();
            assert!(created);
            assert_eq!(fs::read_dir(&local)?.count(), 0);
            fs::remove_dir(&local)?;

            copy.copy(|_| {}, || Ok(future::pending()))?;
            assert_eq!(fs::read_dir(downloads.path())?.count(), 1);
            kade_paths::check_private_directory(&local)?;
            kade_paths::check_private_directory(&local.join("logs/empty"))?;
            assert!(kade_paths::open_private(&local.join("logs/report.bin"))?.is_some());
            assert_eq!(fs::read(local.join(".env.example"))?, b"example");
            assert_eq!(fs::read(local.join("logs/report.bin"))?, data);
            Ok(())
        })
        .await;
    a.close().await?;
    b.close().await?;
    result?
}

#[tokio::test]
async fn large_sparse_files_start_streaming_and_cancel_in_both_directions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let workspace = root.path().join("workspace");
    kade_paths::private_directory(&workspace)?;
    let source = root.path().join("release.tar");
    let size = 600 * 1024 * 1024;
    fs::File::create(&source)?.set_len(size)?;
    let local = root.path().join("download");
    let publisher = Publisher::start(publisher::Services::new(workspace.clone())).await?;
    let result = publisher
        .client(move |client| {
            let upload = [(source.as_path(), RemoteTarget::Private(&client))];
            let download = [(source.to_str().unwrap(), local.as_path())];
            let options = CopyOptions::new(false);

            for (transfer, operation) in [
                (Transfer::Upload(&upload, options), "Upload"),
                (
                    Transfer::Download(&client, LocalTargets::new(&download), options),
                    "Download",
                ),
            ] {
                let (stop, canceled) = oneshot::channel();
                let mut stop = Some(stop);
                let error = transfer
                    .copy(
                        |event| {
                            if let CopyEvent::Progress { done, total, .. } = event
                                && let Some(stop) = stop.take()
                            {
                                assert_eq!(total, size);
                                assert!(done > 0 && done < total);
                                stop.send(()).unwrap();
                            }
                        },
                        || Ok(async { canceled.await.unwrap() }),
                    )
                    .unwrap_err();
                assert!(matches!(error, FileError::Canceled(kind) if kind == operation));
                assert!(stop.is_none());
                assert!(!local.exists());
            }
            Ok(())
        })
        .await;
    publisher.close().await?;
    result??;
    assert_eq!(upload_entries(&workspace)?.len(), 0);
    Ok(())
}

#[tokio::test]
async fn copy_reads_the_admitted_prefix_of_a_growing_log_and_rejects_a_short_read() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    fs::set_permissions(workspace.path(), fs::Permissions::from_mode(0o700))?;
    let local = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(workspace.path().into())).await?;
    let result = publisher
        .client(move |client| {
            let source = local.path().join("output.log");
            let data = vec![5; 256 * 1024];
            let copy = |length| {
                let mut changed = false;
                let target = RemoteTarget::PrivateCopy(&client, CopyKey([1; 32]));
                let result =
                    Transfer::Upload(&[(source.as_path(), target)], CopyOptions::new(false)).copy(
                        |event| {
                            if !changed && matches!(event, CopyEvent::Progress { .. }) {
                                fs::File::options()
                                    .write(true)
                                    .open(&source)
                                    .unwrap()
                                    .set_len(length)
                                    .unwrap();
                                changed = true;
                            }
                        },
                        || Ok(future::pending()),
                    );
                assert!(changed, "{result:?}");
                result
            };
            fs::write(&source, &data)?;
            assert!(matches!(
                copy(data.len() as u64 - 1),
                Err(FileError::Transport(TransportError::SourceChanged))
            ));
            fs::write(&source, &data)?;
            let paths = copy(data.len() as u64 + 1)?;
            assert_eq!(fs::read(&paths[0])?, data);
            Ok::<_, anyhow::Error>(())
        })
        .await;
    publisher.close().await?;
    result?
}

fn copy_live_log(source: &Path, transfer: Transfer<'_>) -> Result<()> {
    let data = vec![19; 8 * 1024 * 1024];
    fs::write(source, &data)?;
    executable(source)?;
    let mut edited = false;
    let paths = transfer.copy(
        |event| {
            if let CopyEvent::Progress { done, total, .. } = event
                && !edited
                && done > 0
                && done < total
            {
                fs::OpenOptions::new()
                    .append(true)
                    .open(source)
                    .unwrap()
                    .write_all(b"next entry")
                    .unwrap();
                edited = true;
            }
        },
        || Ok(future::pending()),
    )?;
    assert!(edited);
    let [saved]: [PathBuf; 1] = paths.try_into().unwrap();
    assert_eq!(fs::metadata(&saved)?.len(), data.len() as u64);
    assert_eq!(fs::read(&saved)?, data);
    check_private_data(&saved)?;
    Ok(())
}

#[tokio::test]
async fn desktop_file_upload_reads_only_the_measured_log() -> Result<()> {
    let root = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(root.path().into())).await?;
    let result = publisher
        .client(move |client| {
            let local = tempfile::tempdir()?;
            let source = local.path().join("live.log");
            let items = [(source.as_path(), RemoteTarget::Private(&client))];
            copy_live_log(&source, Transfer::Upload(&items, CopyOptions::new(false)))
        })
        .await;
    publisher.close().await?;
    result?
}

#[tokio::test]
async fn desktop_file_download_reads_only_the_measured_log() -> Result<()> {
    let root = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(root.path().into())).await?;
    let result = publisher
        .client(move |client| {
            let local = tempfile::tempdir()?;
            let source = root.path().join("live.log");
            let dest = local.path().join("saved");
            let items = [(source.to_str().unwrap(), dest.as_path())];
            copy_live_log(
                &source,
                Transfer::Download(&client, LocalTargets::new(&items), CopyOptions::new(false)),
            )
        })
        .await;
    publisher.close().await?;
    result?
}

#[tokio::test]
async fn desktop_file_relay_reads_only_the_measured_log() -> Result<()> {
    let origin = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let first = Publisher::start(publisher::Services::new(origin.path().into())).await?;
    let second = Publisher::start(publisher::Services::new(destination.path().into())).await?;
    let address = second.host.addr();
    let key = second.key.clone();
    let result = first
        .client(move |client| {
            let peer = super::client_with_key(&address, key)?;
            let source = origin.path().join("live.log");
            let items = [(source.to_str().unwrap(), RemoteTarget::Private(&peer))];
            copy_live_log(
                &source,
                Transfer::Relay(&client, &items, CopyOptions::new(false)),
            )
        })
        .await;
    first.close().await?;
    second.close().await?;
    result?
}

#[tokio::test]
async fn short_or_oversized_desktop_uploads_never_reach_the_host() -> Result<()> {
    let workspace = tempfile::tempdir()?;
    let local = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(workspace.path().into())).await?;

    let result = publisher
        .client(move |client| {
            let source = local.path().join("changing");
            let edit = fs::File::create(&source)?;
            let batch = [(source.as_path(), RemoteTarget::Private(&client))];
            let size = 256 * 1024;
            edit.set_len(size)?;
            let mut changed = false;
            let error = Transfer::Upload(&batch, CopyOptions::new(false))
                .copy(
                    |event| {
                        if !changed && matches!(event, CopyEvent::Progress { .. }) {
                            edit.set_len(size - 1).unwrap();
                            changed = true;
                        }
                    },
                    || Ok(future::pending()),
                )
                .unwrap_err();
            assert!(changed);
            assert!(
                matches!(error, FileError::Transport(TransportError::SourceChanged)),
                "{error}"
            );
            edit.set_len(TransferLimit::File.bytes() + 1)?;
            let error = Transfer::Upload(&batch, CopyOptions::new(false))
                .copy(|_| {}, || Ok(future::pending()))
                .unwrap_err();
            assert!(matches!(
                error,
                FileError::Transfer(TransferError::Size(TransferLimit::File))
            ));
            Ok::<_, anyhow::Error>(())
        })
        .await;
    publisher.close().await?;
    result??;
    assert_eq!(upload_entries(workspace.path())?.len(), 0);
    Ok(())
}

#[tokio::test]
async fn lean_transfer_cancellation() -> Result<()> {
    let remote = tempfile::tempdir()?;
    let publisher = Publisher::start(publisher::Services::new(remote.path().into())).await?;
    let traces = include_str!("../../../tests/fixtures/transfer-cancellation.tsv");
    publisher
        .client(move |client| {
            for row in traces.lines() {
                let [size, cut, outcome] = row.split('\t').collect::<Vec<_>>()[..] else {
                    panic!("Bad cancellation trace {row}");
                };
                let data = vec![23; size.parse()?];
                let expected: bool = outcome.parse()?;
                let copy = |transfer: Transfer<'_>| -> Result<Option<PathBuf>> {
                    let (stop, canceled) = oneshot::channel();
                    let mut stop = Some(stop);
                    let mut cancel = || {
                        if let Some(send) = stop.take() {
                            send.send(()).unwrap_or(());
                        }
                    };
                    if cut == "start" {
                        cancel();
                    }
                    let result = transfer.copy(
                        |event| {
                            let CopyEvent::Progress { done, total, .. } = event else {
                                return;
                            };
                            if cut == "first" || (cut == "last" && done == total) {
                                cancel();
                            }
                        },
                        || {
                            Ok(async {
                                canceled.await.unwrap_or(());
                            })
                        },
                    );
                    if cut == "after" {
                        cancel();
                    }
                    match result {
                        Ok(mut paths) if expected => Ok(paths.pop()),
                        Err(FileError::Canceled(_)) if !expected => Ok(None),
                        result => panic!("Unexpected outcome for {row}: {result:?}"),
                    }
                };
                if let Some(path) = copy(Transfer::Bytes(&[("payload", &data)], &client))? {
                    assert_eq!(fs::read(path)?, data);
                }
                let local = tempfile::tempdir()?;
                let source = local.path().join("source");
                fs::write(&source, &data)?;
                let destination = local.path().join("download");
                let path = copy(Transfer::Download(
                    &client,
                    LocalTargets::new(&[(source.to_str().unwrap(), &destination)]),
                    CopyOptions::new(false),
                ))?;
                assert_eq!(
                    fs::read_dir(local.path())?.count(),
                    1 + usize::from(expected)
                );
                if let Some(path) = path {
                    assert_eq!(path, destination);
                    assert_eq!(fs::read(path)?, data);
                }
            }
            Ok(())
        })
        .await??;
    publisher.close().await?;
    let complete = traces
        .lines()
        .filter(|line| line.ends_with("\ttrue"))
        .count();
    assert_eq!(upload_entries(remote.path())?.len(), complete);
    Ok(())
}
