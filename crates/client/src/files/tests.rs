use super::{CopyEvent, CopyOptions, FileError, LocalTargets, Transfer};
use crate::connection::{Client, ClientPool};
use anyhow::Result;
use iroh::{RelayMode, SecretKey};
use kade_protocol::filesystem::{
    DOWNLOAD_CHECK_SERVICE, DOWNLOAD_SERVICE, PREVIEW_SERVICE, TransferError, TransferLimit,
    UPLOAD_SERVICE, UploadFailure,
};
use kade_transport::iroh::{Device, Error as TransportError, address, listen};
use std::sync::Arc;
use std::time::Duration;
use std::{fs, future, slice};
use tokio::sync::oneshot;
use tokio::{task, time};

const PRIVATE_UPLOAD_PREFIX: usize = 3 + 10 + "file".len();

struct Case {
    size: u64,
    chunks: Vec<Vec<u8>>,
    preview: &'static str,
    download: &'static str,
}

fn transfers() -> impl Iterator<Item = Case> {
    include_str!("../../tests/fixtures/transfer.tsv")
        .lines()
        .map(|line| {
            let [size, chunks, preview, download] = line.split('\t').collect::<Vec<_>>()[..] else {
                panic!("Invalid transfer case {line:?}");
            };

            let chunks = chunks
                .split_terminator(',')
                .enumerate()
                .map(|(i, count)| vec![u8::try_from(i).unwrap(); count.parse().unwrap()])
                .collect();

            Case {
                size: size.parse().unwrap(),
                chunks,
                preview,
                download,
            }
        })
}

impl Case {
    fn payload_bytes(&self) -> u64 {
        self.chunks.iter().map(Vec::len).sum::<usize>() as u64
    }

    fn check(&self, expected: &str, result: Result<Vec<u8>, FileError>) {
        if expected == "ok" {
            assert_eq!(result.unwrap(), self.chunks.concat());
            return;
        }

        let error = result.unwrap_err();
        let actual = match error {
            FileError::Transfer(TransferError::Size(_)) => "limit",
            FileError::Transport(TransportError::TooLong | TransportError::Incomplete) => "length",
            _ => panic!("Unexpected transfer error for {} bytes: {error}", self.size),
        };

        assert_eq!(
            actual, expected,
            "declared {} bytes, got {error}",
            self.size
        );
    }

    fn receive(&self, client: &Client) -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("download");
        let mut received = 0;
        let saved = Transfer::Download(
            client,
            LocalTargets::new(&[("/file", &path)]),
            CopyOptions::new(false),
        )
        .copy(
            |event| {
                let CopyEvent::Progress { done, total, .. } = event else {
                    return;
                };
                assert_eq!(total, self.size);
                assert!(received <= done && done <= total);
                assert!(!path.exists(), "published before the end of the stream");
                received = done;
            },
            || Ok(future::pending()),
        );
        let actual_size = self.payload_bytes();
        assert!(received <= actual_size);
        if self.download == "length" && actual_size < self.size {
            assert_eq!(received, actual_size);
        }
        assert_eq!(
            fs::read_dir(directory.path())?.count(),
            usize::from(self.download == "ok")
        );
        self.check(
            self.download,
            saved.map(|paths| {
                assert_eq!(paths, slice::from_ref(&path));
                assert_eq!(received, self.size);
                fs::read(path).unwrap()
            }),
        );
        self.check(
            self.preview,
            client.preview_file("/file", |_, _| {}, future::pending()),
        );
        Ok(())
    }
}

#[tokio::test]
async fn lean_transfer_lengths() -> Result<()> {
    use anyhow::Context as _;

    let publisher = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let target = publisher.addr();
    let server = publisher.clone();
    let serving = tokio::spawn(async move {
        let connection = server
            .accept()
            .await
            .context("Expected a peer connection")?
            .await?;

        for transfer in transfers() {
            for (expected, request) in [
                (DOWNLOAD_CHECK_SERVICE, b"\x40\x05/file"),
                (DOWNLOAD_SERVICE, b"\x40\x05/file"),
                (PREVIEW_SERVICE, b"\0\x05/file"),
            ] {
                let (mut send, mut recv) = connection.accept_bi().await?;
                let mut service = [0];
                recv.read_exact(&mut service).await?;
                assert_eq!(service, [expected]);
                send.write_all(&[0]).await?;
                assert_eq!(recv.read_to_end(7).await?, request);

                send.write_all(&[0]).await?;
                if expected == DOWNLOAD_CHECK_SERVICE {
                    let size = transfer.payload_bytes();
                    send.write_all(&size.to_be_bytes()).await?;
                    send.finish()?;
                    continue;
                }
                send.write_all(&transfer.size.to_be_bytes()).await?;

                for chunk in &transfer.chunks {
                    send.write_all(chunk).await?;
                }

                send.finish()?;
            }
        }

        connection.closed().await;
        Ok::<_, anyhow::Error>(())
    });

    let result = task::spawn_blocking(move || -> Result<()> {
        let pool = ClientPool::with_device(Arc::new(Device::try_new(SecretKey::generate())?));
        let client = pool.client(&address::ticket(&target)?)?;
        for transfer in transfers() {
            transfer.receive(&client)?;
        }
        Ok(())
    })
    .await;

    publisher.close().await;
    serving.await??;
    result?
}

#[tokio::test]
async fn download_refuses_oversized_batch_before_payload() -> Result<()> {
    use anyhow::Context as _;

    let publisher = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let target = publisher.addr();
    let server = publisher.clone();
    let serving = tokio::spawn(async move {
        let connection = server
            .accept()
            .await
            .context("Expected a peer connection")?
            .await?;
        for (path, size) in [
            (&b"\x40\x06/first"[..], 1),
            (&b"\x40\x07/second"[..], TransferLimit::File.bytes()),
        ] {
            let (mut send, mut recv) = connection.accept_bi().await?;
            let mut service = [0];
            recv.read_exact(&mut service).await?;
            assert_eq!(service, [DOWNLOAD_CHECK_SERVICE]);
            send.write_all(&[0]).await?;
            assert_eq!(recv.read_to_end(path.len()).await?, path);
            send.write_all(&[0]).await?;
            send.write_all(&size.to_be_bytes()).await?;
            send.finish()?;
        }
        assert!(
            connection.accept_bi().await.is_err(),
            "An oversized batch opened a payload stream"
        );
        Ok::<_, anyhow::Error>(())
    });

    let result = task::spawn_blocking(move || -> Result<()> {
        let pool = ClientPool::with_device(Arc::new(Device::try_new(SecretKey::generate())?));
        let client = pool.client(&address::ticket(&target)?)?;
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let mut started = Vec::new();
        let error = Transfer::Download(
            &client,
            LocalTargets::new(&[("/first", &first), ("/second", &second)]),
            CopyOptions::new(false),
        )
        .copy(
            |event| match event {
                CopyEvent::Started(index) => started.push(index),
                _ => panic!("An oversized batch transferred payload or published an entry"),
            },
            || Ok(future::pending()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            FileError::Transfer(TransferError::BatchBytes)
        ));
        assert_eq!(started, [1]);
        assert_eq!(fs::read_dir(directory.path())?.count(), 0);
        Ok(())
    })
    .await;

    publisher.close().await;
    serving.await??;
    result?
}

#[tokio::test]
async fn canceling_a_later_source_check_stops_before_payload() -> Result<()> {
    use anyhow::Context as _;

    let publisher = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let target = publisher.addr();
    let server = publisher.clone();
    let (stop, canceled) = oneshot::channel();
    let (stopped, confirmed) = oneshot::channel();
    let serving = tokio::spawn(async move {
        let connection = server
            .accept()
            .await
            .context("Expected a peer connection")?
            .await?;

        let request = async |path: &[u8]| {
            let (mut send, mut recv) = connection.accept_bi().await?;
            let mut service = [0];
            recv.read_exact(&mut service).await?;
            assert_eq!(service, [DOWNLOAD_CHECK_SERVICE]);
            send.write_all(&[0]).await?;
            assert_eq!(recv.read_to_end(path.len()).await?, path);
            Ok::<_, anyhow::Error>(send)
        };

        let mut first = request(b"\x40\x06/first").await?;
        first.write_all(&[0; 9]).await?;
        first.finish()?;

        let second = request(b"\x40\x07/second").await?;
        stop.send(()).expect("Client waits for the second source");
        assert!(second.stopped().await?.is_some());
        stopped.send(()).expect("Client waits for the stop");
        Ok::<_, anyhow::Error>(())
    });

    let result = task::spawn_blocking(move || -> Result<()> {
        let pool = ClientPool::with_device(Arc::new(Device::try_new(SecretKey::generate())?));
        let client = pool.client(&address::ticket(&target)?)?;
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let mut started = Vec::new();
        let error = Transfer::Download(
            &client,
            LocalTargets::new(&[("/first", &first), ("/second", &second)]),
            CopyOptions::new(false),
        )
        .copy(
            |event| {
                let CopyEvent::Started(index) = event else {
                    panic!("The canceled copy sent payload or published an entry");
                };
                started.push(index);
            },
            || Ok(async { canceled.await.expect("Cancellation request") }),
        )
        .unwrap_err();
        assert!(matches!(error, FileError::Canceled("Download")), "{error}");
        assert_eq!(started, [1]);
        assert_eq!(fs::read_dir(directory.path())?.count(), 0);
        confirmed.blocking_recv()?;
        Ok(())
    });

    let result = time::timeout(Duration::from_secs(5), result).await;
    publisher.close().await;
    result???;
    serving.await?
}

#[tokio::test]
async fn upload_keeps_a_reply_after_the_publisher_stops_reading() -> Result<()> {
    const SERVICE_ACCEPTED: [u8; 1] = [0];
    const ITEM_ACCEPTED: [u8; 1] = [0];
    use anyhow::Context as _;

    let publisher = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let target = publisher.addr();
    let server = publisher.clone();
    let (delivered, confirmed) = oneshot::channel();
    let serving = tokio::spawn(async move {
        let connection = server
            .accept()
            .await
            .context("Expected a publisher peer")?
            .await?;
        let partial = UploadFailure::encode(1, "project/report", "Permission denied")?;

        for reply in [
            &b"\x01The publisher has no --write-dir grant for this destination"[..],
            &b"\x01Cannot access the host file. File too large"[..],
            &partial,
        ] {
            let (mut send, mut recv) = connection.accept_bi().await?;
            let mut service = [0];
            recv.read_exact(&mut service).await?;
            assert_eq!(service, [UPLOAD_SERVICE]);
            send.write_all(&SERVICE_ACCEPTED).await?;
            let mut prefix = [0; PRIVATE_UPLOAD_PREFIX];
            recv.read_exact(&mut prefix).await?;
            send.write_all(&ITEM_ACCEPTED).await?;
            recv.read_exact(&mut [0]).await?;
            recv.stop(0u32.into())?;

            // Keep the response half open so STOP_SENDING can reach the client before the reply.
            time::sleep(Duration::from_millis(100)).await;
            send.write_all(reply).await?;
            send.finish()?;
            assert!(
                time::timeout(Duration::from_secs(2), send.stopped())
                    .await??
                    .is_none()
            );
        }
        delivered.send(()).expect("Client is waiting for delivery");
        Ok::<_, anyhow::Error>(())
    });

    let result = task::spawn_blocking(move || -> Result<()> {
        let pool = ClientPool::with_device(Arc::new(Device::try_new(SecretKey::generate())?));
        let client = pool.client(&address::ticket(&target)?)?;
        let payload = vec![0; 16 * 1024 * 1024];
        let copy = || {
            Transfer::Bytes(&[("file", &payload)], &client)
                .copy(|_| {}, || Ok(future::pending()))
                .unwrap_err()
        };

        for expected in [
            "The publisher has no --write-dir grant for this destination",
            "Cannot access the host file. File too large",
        ] {
            let error = copy();
            assert!(
                matches!(&error, FileError::Rejected(reason) if reason == expected),
                "{error}"
            );
        }
        let error = copy();
        let FileError::UploadCommit(failure) = error else {
            panic!("Expected a publication failure, got {error}");
        };
        assert_eq!(failure.published(), 1);
        assert_eq!(failure.entry(), "project/report");
        assert_eq!(failure.reason(), "Permission denied");
        confirmed.blocking_recv()?;
        Ok(())
    });

    let result = time::timeout(Duration::from_secs(5), result).await;
    publisher.close().await;
    result???;
    serving.await?
}

#[tokio::test]
async fn canceling_while_waiting_for_the_upload_receipt_reports_uncertainty() -> Result<()> {
    use anyhow::Context as _;

    let publisher = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let target = publisher.addr();
    let server = publisher.clone();
    let (stop, canceled) = oneshot::channel();
    let (stopped, confirmed) = oneshot::channel();
    let serving = tokio::spawn(async move {
        let connection = server
            .accept()
            .await
            .context("Expected a publisher peer")?
            .await?;
        let (mut send, mut recv) = connection.accept_bi().await?;
        let mut service = [0];
        recv.read_exact(&mut service).await?;
        assert_eq!(service, [UPLOAD_SERVICE]);
        send.write_all(&[0]).await?;
        let mut prefix = [0; PRIVATE_UPLOAD_PREFIX];
        recv.read_exact(&mut prefix).await?;
        send.write_all(&[0]).await?;
        let mut data = [0; 4];
        recv.read_exact(&mut data).await?;
        assert_eq!(&data, b"data");
        send.write_all(&[0]).await?;
        drop(recv.read_to_end(0).await?);

        stop.send(()).expect("Upload is waiting for its receipt");
        assert!(
            time::timeout(Duration::from_secs(2), send.stopped())
                .await??
                .is_some()
        );
        stopped
            .send(())
            .expect("Client is waiting for the publisher");
        Ok::<_, anyhow::Error>(())
    });

    let result = task::spawn_blocking(move || -> Result<()> {
        let pool = ClientPool::with_device(Arc::new(Device::try_new(SecretKey::generate())?));
        let client = pool.client(&address::ticket(&target)?)?;
        let error = Transfer::Bytes(&[("file", b"data")], &client)
            .copy(
                |_| {},
                || Ok(async { canceled.await.expect("Cancellation request") }),
            )
            .unwrap_err();
        assert!(
            matches!(&error, FileError::UploadUnconfirmed(source)
                if matches!(**source, FileError::Canceled("Upload"))),
            "{error:?}"
        );
        confirmed.blocking_recv()?;
        Ok(())
    });

    let result = time::timeout(Duration::from_secs(5), result).await;
    publisher.close().await;
    result???;
    serving.await?
}

#[tokio::test]
async fn last_progress_can_cancel_in_the_same_poll_as_delivery() {
    let (stop, canceled) = oneshot::channel();
    let staged = super::stage(
        "Download",
        async {
            canceled.await.unwrap();
        },
        async {
            stop.send(()).unwrap();
            Ok(())
        },
    )
    .await;
    assert!(matches!(staged, Err(FileError::Canceled("Download"))));
}
