use super::Publisher;
use anyhow::{Result, ensure};
use std::time::Duration;
use tokio::io::BufReader;
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::time;

#[tokio::test]
async fn only_the_named_socket_is_open_until_the_client_stops() -> Result<()> {
    use anyhow::Context as _;
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};

    time::timeout(Duration::from_secs(30), async {
        let (workspace, _socket) = super::workspace()?;
        let root = workspace.path();
        let id = super::output(super::run(root, "client", &["id"], "").await?)?;
        let host = Publisher::serve(root, &["--allow", &id, "--reverse-socket", "reports"]).await?;

        let path = root.join("local.sock");
        let service = UnixListener::bind(&path)?;
        let path = path.to_str().context("Invalid test path")?;

        let denied = super::run(
            root,
            "client",
            &["reverse-socket", "private", path],
            &host.ticket,
        )
        .await?;
        ensure!(!denied.status.success() && !root.join("reverse-private.sock").exists());

        let remote = root.join("reverse-reports.sock");

        for signal in ["-TERM", "-INT"] {
            let mut client =
                super::peer(root, "client", &["reverse-socket", "reports", path]).spawn()?;
            client
                .stdin
                .take()
                .unwrap()
                .write_all(host.ticket.as_bytes())
                .await?;

            let mut lines = BufReader::new(client.stdout.take().unwrap()).lines();
            ensure!(
                lines.next_line().await?.as_deref()
                    == Some("Host workspace socket reverse-reports.sock")
            );
            ensure!(remote.metadata()?.permissions().mode() & 0o777 == 0o600);

            if signal == "-TERM" {
                let mut request = UnixStream::connect(&remote).await?;
                let (mut local, _) = service.accept().await?;
                request.write_all(b"report").await?;
                request.shutdown().await?;
                let mut bytes = Vec::new();
                local.read_to_end(&mut bytes).await?;
                ensure!(bytes == b"report");

                local.write_all(b"done").await?;
                local.shutdown().await?;
                bytes.clear();
                request.read_to_end(&mut bytes).await?;
                ensure!(bytes == b"done");
            }

            let pid = client.id().context("Client exited before shutdown")?;
            ensure!(
                Command::new("kill")
                    .args([signal, &pid.to_string()])
                    .status()
                    .await?
                    .success()
            );
            super::output(client.wait_with_output().await?)?;
            ensure!(!remote.try_exists()?, "Socket remained after {signal}");
        }

        Ok(())
    })
    .await?
}
