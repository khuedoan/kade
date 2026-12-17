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
