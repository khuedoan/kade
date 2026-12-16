use super::{Feed, Record, SCHEMA, WORKSPACE_PROTOCOL};
use crate::{Architecture, Channel, Digest, Target};
use anyhow::{Context as _, Result};
use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer as _, SigningKey};
use semver::Version;
use std::fs;
use std::io::Read as _;
use url::Url;

fn sign(key: &SigningKey, record: &Record) -> Result<Vec<u8>> {
    let payload = serde_json::to_string(record)?;
    let signature = key.sign(payload.as_bytes());
    Ok(serde_json::to_vec(&serde_json::json!({
        "payload": payload,
        "signature": HEXLOWER.encode(&signature.to_bytes()),
    }))?)
}

#[test]
fn requires_the_pinned_signature_target_channel_and_artifact() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    for path in ["artifacts", "stable", "preview"] {
        fs::create_dir(root.join(path))?;
    }
    let base = Url::from_directory_path(root).map_err(|()| anyhow::anyhow!("Invalid test path"))?;
    let key = SigningKey::from_bytes(&[7; 32]);
    let other_key = SigningKey::from_bytes(&[8; 32]);
    let public = HEXLOWER.encode(key.verifying_key().as_bytes());
    let feed = Feed::pinned(base.as_str(), &public, "1".parse()?)?;
    let binary = b"test content";
    let target = Target::LinuxHost(Architecture::Aarch64);
    let digest = Digest::read(binary.as_slice())?;
    let record = Record {
        schema: SCHEMA,
        feed: base,
        channel: Channel::Stable,
        target,
        sequence: "2".parse()?,
        version: Version::new(0, 2, 0),
        protocol: WORKSPACE_PROTOCOL,
        bytes: binary.len() as u64,
        sha256: digest,
        tree: None,
    };

    let index = root.join(format!("stable/{target}.json"));
    let artifact = root.join(format!("artifacts/{digest}"));
    assert!(
        feed.check(Channel::Stable, target)?.is_none(),
        "absent channel"
    );
    fs::write(&index, sign(&other_key, &record)?)?;
    assert!(
        feed.check(Channel::Stable, target).is_err(),
        "untrusted signer"
    );

    let evidence = sign(&key, &record)?;
    fs::write(&index, &evidence)?;
    fs::write(root.join(format!("preview/{target}.json")), &evidence)?;
    assert!(
        feed.check(Channel::Preview, target).is_err(),
        "wrong channel"
    );
    assert!(
        feed.verify(Target::LinuxHost(Architecture::X86_64), &evidence)
            .is_err(),
        "wrong target"
    );
    let offer = feed
        .check(Channel::Stable, target)?
        .context("Missing signed offer")?;
    assert_eq!(offer.sequence(), "2".parse()?);
    fs::write(&artifact, b"test changed")?;
    assert!(feed.download(&offer).is_err(), "changed artifact");
    fs::write(&artifact, binary)?;
    let mut stream = feed.download(&offer)?.into_host()?;
    let mut downloaded = Vec::new();
    stream.read_to_end(&mut downloaded)?;
    assert_eq!(downloaded, binary);
    Ok(())
}
