use super::{Publisher, client_with_key};
use crate::publisher::Services;
use anyhow::Result;
use kade_client::files::{CopyEvent, CopyOptions, LocalTargets, RemoteTarget, Transfer};
use std::{fs, future};

#[tokio::test]
async fn a_short_folder_read_reports_the_source_failure_on_download_and_relay() -> Result<()> {
    let origin = tempfile::tempdir()?;
    let destination = tempfile::tempdir()?;
    let source = Publisher::start(Services::new(origin.path().into())).await?;
    let target = Publisher::start(Services::new(destination.path().into())).await?;
    let address = target.host.addr();
    let key = target.key.clone();

    let result = source
        .client(move |client| {
            let peer = client_with_key(&address, key)?;
            let folder = origin.path().join("project");
            fs::create_dir(&folder)?;
            let file = fs::File::create(folder.join("private-member"))?;
            let path = folder.to_str().unwrap();
            let local = tempfile::tempdir()?;
            let output = local.path().join("copy");
            let downloads = [(path, output.as_path())];
            let relays = [(path, RemoteTarget::Private(&peer))];
            let options = CopyOptions::new(true);

            for copy in [
                Transfer::Download(&client, LocalTargets::new(&downloads), options),
                Transfer::Relay(&client, &relays, options),
            ] {
                file.set_len(16 * 1024 * 1024)?;
                let mut truncated = false;
                let error = copy
                    .copy(
                        |event| {
                            if !truncated && matches!(event, CopyEvent::Progress { .. }) {
                                file.set_len(0).unwrap();
                                truncated = true;
                            }
                        },
                        || Ok(future::pending()),
                    )
                    .unwrap_err();
                assert!(truncated, "{error}");
                assert_eq!(
                    error.to_string(),
                    "A source file changed or the host could not read it. Check the source host log"
                );
            }
            assert_eq!(fs::read_dir(local.path())?.count(), 0);
            Ok(())
        })
        .await;
    source.close().await?;
    target.close().await?;
    result?
}
