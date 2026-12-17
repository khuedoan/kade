use super::local::OwnerListener;
use kade_transport::iroh::EndpointId;
use kade_transport::iroh::publisher::ID_SOCKET;
use std::io;
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt as _;
use tokio::time;

pub(super) async fn serve(workspace: &Path, id: EndpointId) {
    if let Err(error) = serve_id(workspace, id).await {
        tracing::warn!(%error, "Cannot serve the local publisher ID");
    }
}

async fn serve_id(workspace: &Path, id: EndpointId) -> io::Result<()> {
    let listener = OwnerListener::bind(&workspace.join(ID_SOCKET))?;
    loop {
        let mut stream = listener.accept().await?;
        drop(time::timeout(Duration::from_millis(100), stream.write_all(id.as_bytes())).await);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kade_transport::iroh::publisher::read_id;

    use kade_transport::local;
    use std::env;
    use tokio::task;

    #[tokio::test]
    async fn pane_handoff_reads_the_running_publishers_public_id() -> anyhow::Result<()> {
        let root = kade_paths::private_tempdir_in(&env::temp_dir(), "kade-handoff-")?;
        let id = "5866666666666666666666666666666666666666666666666666666666666666".parse()?;
        read_id(root.path()).unwrap_err();

        let directory = root.path().to_owned();
        let owner = serve(&directory, id);
        let check = async {
            let socket = directory.join(ID_SOCKET);
            let address = local::address(&socket)?;
            while !address.as_ref().exists() {
                time::sleep(Duration::from_millis(10)).await;
            }
            let path = directory.clone();
            task::spawn_blocking(move || read_id(&path)).await?
        };
        tokio::select! {
            () = owner => anyhow::bail!("The public ID socket stopped"),
            reply = time::timeout(Duration::from_secs(2), check) => assert_eq!(reply??, id),
        }

        read_id(root.path()).unwrap_err();
        Ok(())
    }
}
