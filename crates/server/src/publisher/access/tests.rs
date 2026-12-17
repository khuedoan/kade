use super::{Access, InvitationMode, Phase, Verification};
use crate::publisher;
use crate::publisher::local::OwnerListener;
use anyhow::Result;
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use kade_protocol::terminal::TERMINAL_SERVICE;
use kade_transport::iroh::listen;
use kade_transport::iroh::service::{Protocol, open_service};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;
use tokio::time;

#[test]
fn replacing_an_invitation_invalidates_the_previous_code() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut access = Access::open(HashSet::new(), root.path().join("paired.json"))?;
    let first = access.invite(InvitationMode::Automatic)?;
    let second = access.invite(InvitationMode::Automatic)?;
    let device = SecretKey::generate().public();
    assert!(!access.redeem(device, &first)?);
    assert!(!access.allows(&device));
    assert!(access.redeem(device, &second)?);
    Ok(())
}

#[test]
fn removing_a_grant_invalidates_an_outstanding_invite() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("paired.json");
    let mut access = Access::open(HashSet::new(), path.clone())?;
    let device = SecretKey::generate().public();
    access.save(device)?;
    let token = access.invite(InvitationMode::Automatic)?;
    super::update_paired(&path, |devices| devices.remove(&device))?;
    let other = SecretKey::generate().public();
    assert!(!access.redeem(other, &token)?);
    assert!(super::load(&path)?.is_empty());
    let fresh = access.invite(InvitationMode::Automatic)?;
    assert!(access.refresh());
    assert!(!access.allows(&device));
    assert!(access.redeem(other, &fresh)?);
    Ok(())
}

#[test]
fn invalid_device_lock_keeps_the_saved_grants() -> Result<()> {
    use std::fs;
    use std::os::unix::fs as unix;

    let root = tempfile::tempdir()?;
    let path = root.path().join("paired.json");
    let peer = SecretKey::generate().public();
    super::update_paired(&path, |devices| devices.insert(peer))?;

    let lock = root.path().join("paired.json.lock");
    fs::remove_file(&lock)?;
    unix::symlink(&path, &lock)?;

    assert!(
        super::update_paired(&path, |devices| devices.remove(&peer)).is_err(),
        "A symlink cannot protect the device list"
    );
    assert_eq!(super::load(&path)?, BTreeSet::from([peer]));

    Ok(())
}

#[test]
fn approval_does_not_hide_a_concurrent_revocation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("paired.json");
    let old = SecretKey::generate().public();
    let new = SecretKey::generate().public();
    super::update_paired(&path, |devices| devices.insert(old))?;

    let mut access = Access::open(HashSet::new(), path.clone())?;
    let token = access.invite(InvitationMode::Confirm)?;
    let _client = access.request(new, &token, "12345678").expect("pending");
    super::update_paired(&path, |devices| devices.remove(&old))?;

    access.accept("12345678")?;
    assert!(access.finish_confirmation(new, "12345678", Verification::Confirmed)?);

    assert!(
        access.refresh(),
        "notify open connections of the revocation"
    );
    assert!(!access.allows(&old));
    assert!(access.allows(&new));

    Ok(())
}

#[test]
fn pending_lists_live_requests_and_never_reuses_a_code() -> Result<()> {
    let mut access = Access::default();
    let token = access.invite(InvitationMode::Confirm)?;
    let peer = SecretKey::generate().public();

    let _last = access.request(peer, &token, "22").expect("pending");
    let _first = access.request(peer, &token, "11").expect("pending");
    drop(access.request(peer, &token, "33").expect("pending"));
    assert!(access.pending().eq([("11", peer), ("22", peer)]));

    access.accept("33").unwrap_err();
    access.reject("11")?;
    for code in ["11", "22", "33"] {
        assert!(access.request(peer, &token, code).is_none(), "{code}");
    }

    for index in 3..super::MAX_REQUESTS {
        drop(
            access
                .request(peer, &token, &format!("new{index}"))
                .expect("room"),
        );
    }
    assert!(access.request(peer, &token, "extra").is_none());
    assert!(access.pending().eq([("22", peer)]));

    Ok(())
}

#[test]
fn approval_cannot_outlive_the_invitation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("paired.json");
    let mut access = Access::open(HashSet::new(), path.clone())?;
    let token = access.invite(InvitationMode::Confirm)?;
    let peer = SecretKey::generate().public();

    let client = access.request(peer, &token, "88").expect("pending");
    access.accept("88")?;
    assert!(client.has_changed()?);
    access.invitation.as_mut().expect("verifying").expires = Instant::now();

    assert!(!access.finish_confirmation(peer, "88", Verification::Confirmed)?);
    assert!(!access.allows(&peer));
    assert!(super::load(&path)?.is_empty());

    Ok(())
}

fn assert_only_notified(clients: &BTreeMap<&str, watch::Receiver<()>>, code: &str, action: &str) {
    let notified = clients.iter().filter_map(|(key, client)| {
        client
            .has_changed()
            .is_ok_and(|changed| changed)
            .then_some(*key)
    });
    assert!(notified.eq([code]), "wrong client notified after {action}");
}

#[test]
fn lean_pairing_traces() -> Result<()> {
    let traces = include_str!("../../../tests/fixtures/pairing.tsv");
    assert_eq!(traces.lines().count(), 26);

    let devices = [
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    ];
    let device = |id: &str| devices[id.parse::<usize>().expect("device number") - 1];
    let number = |id| {
        devices
            .iter()
            .position(|peer| *peer == id)
            .expect("test peer")
            + 1
    };

    for line in traces.lines() {
        let (actions, snapshots) = line.split_once('\t').expect("Lean trace");
        let root = tempfile::tempdir()?;
        let path = root.path().join("paired.json");

        let mut access = Access::open(HashSet::new(), path.clone())?;
        let token = access.invite(InvitationMode::Confirm)?;
        let mut clients = BTreeMap::new();
        let mut actual = Vec::new();

        for action in actions.split(',') {
            let words: Vec<_> = action.split_whitespace().collect();
            let result = match words.as_slice() {
                [kind @ ("request" | "invalid"), peer, code] => {
                    let mut supplied = token;
                    if *kind == "invalid" {
                        supplied[0] ^= 1;
                    }

                    let decision = access.request(device(peer), &supplied, code);
                    let pending = decision.is_some();
                    if let Some(rx) = decision {
                        clients.insert(*code, rx);
                    }

                    Some(pending)
                }
                ["disconnect", code] => {
                    clients.remove(code);
                    if let Some(Phase::Verifying { request, .. }) =
                        access.invitation.as_ref().map(|i| &i.phase)
                    {
                        assert!(!access.finish_confirmation(
                            request.peer,
                            code,
                            Verification::Unconfirmed
                        )?);
                    }

                    None
                }
                ["respond", peer, code] => {
                    Some(access.finish_confirmation(device(peer), code, Verification::Confirmed)?)
                }
                ["expire"] => {
                    access.invitation.as_mut().expect("open invitation").expires = Instant::now();
                    access.refresh();
                    None
                }
                ["revoke", peer] => {
                    super::update_paired(&path, |paired| paired.remove(&device(peer)))?;
                    access.refresh();
                    None
                }
                ["accept", code] => Some(access.accept(code).is_ok()),
                ["reject", code] => Some(access.reject(code).is_ok()),
                ["cancel"] => Some(access.cancel().is_ok()),
                _ => anyhow::bail!("Unknown pairing action {action}"),
            };

            let reply = match result {
                Some(true) => "ok",
                Some(false) => "error",
                None => "-",
            };

            let saved = super::load(&path)?;
            assert!(saved.len() <= 1, "{actions}");
            for peer in &devices {
                assert_eq!(access.allows(peer), saved.contains(peer), "{actions}");
            }

            let paired = saved.first().copied().map_or(0, number);

            let state = match access.invitation.as_ref().map(|i| &i.phase) {
                Some(Phase::Verifying { code, request }) => {
                    assert_only_notified(&clients, code, action);
                    format!("verify{code}={}", number(request.peer))
                }
                Some(Phase::Pending(_)) => "open".into(),
                _ => "closed".into(),
            };

            let pending: Vec<_> = access
                .pending()
                .map(|(code, id)| format!("{code}={}", number(id)))
                .collect();
            actual.push(format!("{reply}/{state}/{paired}/{}", pending.join("+")));
        }

        assert_eq!(actual.join(","), snapshots, "{actions}");
    }

    Ok(())
}

#[tokio::test]
async fn an_invitation_pairs_only_one_authenticated_device() -> Result<()> {
    time::timeout(Duration::from_secs(20), pair_two_devices()).await?
}

async fn redeem(client: &Endpoint, address: EndpointAddr, token: &[u8; 32]) -> Result<u8> {
    let peer = client
        .connect(address, Protocol::Pair(InvitationMode::Automatic).alpn())
        .await?;
    let (mut send, mut recv) = peer.open_bi().await?;
    send.write_all(token).await?;
    send.finish()?;

    let mut reply = [1];
    recv.read_exact(&mut reply).await?;
    Ok(reply[0])
}

async fn pair_two_devices() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("paired.json");
    let backend = OwnerListener::bind(&root.path().join("tty.sock"))?;
    let reply = tokio::spawn(async move {
        let mut stream = backend.accept().await?;
        publisher::tests::read_peer(&mut stream).await?;
        let mut request = [0; 4];
        stream.read_exact(&mut request).await?;
        assert_eq!(&request, b"ping");
        stream.write_all(b"pong").await
    });

    let mut access = Access::open(HashSet::new(), path.clone())?;
    let token = access.invite(InvitationMode::Automatic)?;

    let endpoint = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let server = endpoint.clone();
    let dir = root.path().to_path_buf();
    let serve = tokio::spawn(async move {
        let services = publisher::Services::new(dir);
        publisher::serve_with_access(&server, services, access).await;
    });

    let left = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let right = listen(SecretKey::generate(), RelayMode::Disabled, None).await?;
    let address = endpoint.addr();
    assert_eq!(redeem(&left, address.clone(), &[0; 32]).await?, 1);

    let (a, b) = tokio::join!(
        redeem(&left, address.clone(), &token),
        redeem(&right, address.clone(), &token)
    );
    let (a, b) = (a?, b?);
    let winner = match (a, b) {
        (0, 1) => &left,
        (1, 0) => &right,
        _ => anyhow::bail!("Two different devices drew {a} and {b}"),
    };

    assert_eq!(redeem(winner, address.clone(), &token).await?, 0);
    check_saved_device(&path, winner.id(), &token)?;

    let connection = winner
        .connect(address.clone(), Protocol::Workspace.alpn())
        .await?;
    let (mut send, mut recv) =
        open_service(&connection.clone().try_into()?, &[TERMINAL_SERVICE]).await?;
    send.write_all(b"ping").await?;
    let mut response = [0; 4];
    recv.read_exact(&mut response).await?;
    assert_eq!(&response, b"pong");
    reply.await??;

    super::update_paired(&path, |devices| devices.remove(&winner.id()))?;
    assert!(
        connection
            .closed()
            .await
            .to_string()
            .contains("device revoked")
    );
    assert_eq!(redeem(winner, address, &token).await?, 1);

    left.close().await;
    right.close().await;
    endpoint.close().await;
    serve.await?;

    Ok(())
}

fn check_saved_device(path: &Path, winner: iroh::EndpointId, token: &[u8; 32]) -> Result<()> {
    assert_eq!(super::load(path)?, BTreeSet::from([winner]));

    let mut restarted = Access::open(HashSet::new(), path.to_owned())?;
    assert!(restarted.redeem(winner, token)?);

    let other = SecretKey::generate().public();
    let next = restarted.invite(InvitationMode::Automatic)?;
    restarted
        .invitation
        .as_mut()
        .expect("automatic invitation")
        .expires = Instant::now();
    assert!(!restarted.redeem(other, &next)?);
    assert!(!Access::manual([other].into()).allows(&winner));

    Ok(())
}
