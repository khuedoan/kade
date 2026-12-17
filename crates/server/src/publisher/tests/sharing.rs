//! Check that paired clients share records and that a restart preserves them.

use crate::publisher;
use anyhow::{Result, bail};
use iroh::{EndpointAddr, RelayMode, SecretKey};
use kade_client::connection::{Client, ClientPool};
use kade_protocol::shared::{HostEdit, HostEntry, MAX_HOSTS, Request, Response};
use kade_transport::iroh::{Device, address, listen};
use std::slice;
use std::sync::Arc;

async fn hosts(client: &Client) -> Result<Vec<HostEntry>> {
    let Response::Hosts(hosts) = client.shared_async(&Request::Hosts).await? else {
        bail!("Expected a shared host list");
    };
    Ok(hosts)
}

pub(super) async fn run(
    first: &Arc<Device>,
    second: &Arc<Device>,
    unknown: &Arc<Device>,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let host_key = SecretKey::generate();
    let start = || async {
        let server = listen(host_key.clone(), RelayMode::Disabled, None).await?;
        let endpoint = server.clone();
        let path = root.path().to_owned();
        let allowed = [first.id(), second.id()].into();
        let task = tokio::spawn(async move { publisher::serve(&endpoint, path, allowed).await });
        Ok::<_, anyhow::Error>((server, task))
    };

    let (server, task) = start().await?;
    let target = server.addr();
    let route = address::ticket(&target)?;
    let client = |device| ClientPool::with_device(device).client(&route);
    let laptop = client(Arc::clone(first))?;
    let workstation = client(Arc::clone(second))?;
    let stranger = client(Arc::clone(unknown))?;

    let saved = HostEntry {
        id: target.id.to_string(),
        name: "Build server".into(),
        route: Some(route),
    };
    laptop
        .shared_async(&Request::EditHosts {
            edits: vec![HostEdit::Save(saved.clone())],
        })
        .await?;
    assert_eq!(hosts(&workstation).await?, slice::from_ref(&saved));

    stranger.shared_async(&Request::Hosts).await.unwrap_err();

    task.abort();
    server.close().await;

    let (server, task) = start().await?;
    let target = server.addr();
    let workstation =
        ClientPool::with_device(Arc::clone(second)).client(&address::ticket(&target)?)?;
    assert_eq!(hosts(&workstation).await?, slice::from_ref(&saved));

    workstation
        .shared_async(&Request::EditHosts {
            edits: vec![HostEdit::Forget { id: saved.id }],
        })
        .await?;
    assert_eq!(hosts(&workstation).await?, []);

    edit_full_list(&workstation).await?;

    task.abort();
    server.close().await;
    Ok(())
}

async fn edit_full_list(workstation: &Client) -> Result<()> {
    fn new_entry() -> Result<HostEntry> {
        let target =
            EndpointAddr::new(SecretKey::generate().public()).with_ip_addr("127.0.0.1:9".parse()?);
        Ok(HostEntry {
            id: target.id.to_string(),
            name: "Build server".into(),
            route: Some(address::ticket(&target)?),
        })
    }

    let edits = (0..MAX_HOSTS)
        .map(|_| new_entry().map(HostEdit::Save))
        .collect::<Result<Vec<_>>>()?;
    let old = edits[0].id().to_owned();
    workstation
        .shared_async(&Request::EditHosts { edits })
        .await?;

    let before = hosts(workstation).await?;
    assert_eq!(before.len(), MAX_HOSTS);

    let extra = new_entry()?;
    workstation
        .shared_async(&Request::EditHosts {
            edits: vec![HostEdit::Save(extra.clone())],
        })
        .await
        .unwrap_err();
    assert_eq!(hosts(workstation).await?, before);

    workstation
        .shared_async(&Request::EditHosts {
            edits: vec![
                HostEdit::Save(extra.clone()),
                HostEdit::Forget { id: old.clone() },
            ],
        })
        .await?;
    let hosts = hosts(workstation).await?;
    assert_eq!(hosts.len(), MAX_HOSTS);
    assert!(hosts.contains(&extra));
    assert!(hosts.iter().all(|host| host.id != old));

    Ok(())
}
