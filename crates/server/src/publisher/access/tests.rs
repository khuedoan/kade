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
