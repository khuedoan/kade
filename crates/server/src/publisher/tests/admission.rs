use crate::publisher::local::OwnerListener;
use crate::publisher::{self, Access, InvitationMode, Services, Shared, handle_connection};
use anyhow::{Context as _, Result};
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode, SecretKey};
use kade_protocol::terminal::TERMINAL_SERVICE;
use kade_transport::iroh::listener::Network;
use kade_transport::iroh::service::{Protocol, open_service};
use kade_transport::iroh::{Connection, ConnectionState, listen};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{env, fs};
use tokio::sync::watch;
use tokio::time::timeout;

#[tokio::test]
async fn an_existing_publisher_excludes_a_second_publication() -> Result<()> {
    let dir = kade_paths::private_tempdir_in(&env::temp_dir(), "kade-")?;
    let _owner = kade_paths::lock(&dir.path().join("publisher.lock"))?;
    let devices = publisher::Devices {
        allowed: HashSet::from([SecretKey::generate().public()]),
        ..Default::default()
    };
    let result = publisher::Publisher::bind(
        Services::new(dir.path().into()),
        devices,
        Network::DIRECT_ONLY,
        None,
    )
    .await;
    assert!(
        matches!(result, Err(publisher::Error::Lock(source)) if source.kind() == ErrorKind::WouldBlock)
    );
    Ok(())
}

#[tokio::test]
async fn a_revoked_stream_cannot_reach_the_workspace_before_notification() -> Result<()> {
    timeout(Duration::from_secs(10), async {
        let private = tempfile::tempdir()?;
        let listener = OwnerListener::bind(&private.path().join("tty.sock"))?;
        let host = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
        let client = Endpoint::bind(presets::Minimal).await?;
        let (outgoing, incoming) = tokio::join!(
            client.connect(host.addr(), Protocol::Workspace.alpn()),
            async {
                let incoming = host.accept().await.context("publisher stopped")?;
                Ok::<_, anyhow::Error>(incoming.await?)
            }
        );
        let link = Connection::try_from(outgoing?)?;
        let incoming = Connection::try_from(incoming?)?;
        assert_eq!(link.peer(), host.id());
        assert_eq!(incoming.peer(), client.id());
        assert_eq!(incoming.protocol(), Protocol::Workspace);
        assert_eq!(link.state(), ConnectionState::Open);
        let access = Arc::new(Mutex::new(Access::manual([client.id()].into())));
        let (_notify, changes) = watch::channel(());
        let serving = tokio::spawn(handle_connection(
            incoming,
            Arc::new(Services::new(private.path().into())),
            Arc::new(host.secret_key().clone()),
            Arc::new(Shared::new(private.path().join("shared.json"))),
            Arc::clone(&access),
            changes,
        ));

        let _active = open_service(&link, &[TERMINAL_SERVICE]).await?;
        let _backend = listener.accept().await?;
        *access.lock().unwrap() = Access::manual(HashSet::new());
        open_service(&link, &[TERMINAL_SERVICE])
            .await
            .expect_err("revoked device opened a stream");
        serving.await?;
        assert_eq!(link.state(), ConnectionState::Denied);
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .expect_err("a revoked stream reached the workspace socket");

        client.close().await;
        host.close().await;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn only_grant_changes_wake_connected_devices() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("paired.json");
    let access = Access::open(HashSet::new(), path.clone())?;
    let access = Arc::new(Mutex::new(access));
    let (changes, mut observer) = watch::channel(());
    let refresh = || publisher::refresh_devices(Arc::clone(&access), &changes);
    let peer = SecretKey::generate().public();

    refresh().await;
    assert!(!observer.has_changed()?);

    let mut other = Access::open(HashSet::new(), path.clone())?;
    let token = other.invite(InvitationMode::Automatic)?;
    assert!(other.redeem(peer, &token)?);
    refresh().await;
    assert!(observer.has_changed()?);
    assert!(access.lock().unwrap().allows(&peer));

    observer.mark_unchanged();
    refresh().await;
    assert!(!observer.has_changed()?);

    fs::remove_file(path)?;
    refresh().await;
    assert!(observer.has_changed()?);
    assert!(!access.lock().unwrap().allows(&peer));

    Ok(())
}
