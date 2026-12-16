use crate::artifact::{VerifiedArtifact, pack, retain_pair, tree_digest, validate_pair};
use crate::identity::decode_hex;
use crate::{Channel, Digest, Sequence, Target};
use anyhow::{Context as _, Result, bail, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::Path;
use std::time::Duration;
use url::Url;

const SCHEMA: u8 = 1;
pub(super) const MAX_ARTIFACT: u64 = 512 * 1024 * 1024;

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u8,
    feed: Url,
    channel: Channel,
    target: Target,
    sequence: Sequence,
    version: Version,
    protocol: u16,
    bytes: u64,
    sha256: Digest,
    tree: Option<Digest>,
}

impl Record {
    fn validate(&self) -> Result<()> {
        ensure!(self.schema == SCHEMA, "Unsupported release record format");
        ensure!(
            self.bytes > 0
                && self.bytes <= MAX_ARTIFACT
                && self.tree.is_some() == self.target.is_desktop(),
            "Invalid release artifact metadata"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

/// A verified offer for a particular release artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    record: Record,
    evidence: Vec<u8>,
}

impl Offer {
    /// The signed release number.
    #[must_use]
    pub const fn sequence(&self) -> Sequence {
        self.record.sequence
    }

    /// The signed software version.
    #[must_use]
    pub const fn version(&self) -> &Version {
        &self.record.version
    }

    /// The workspace protocol supported by the release.
    #[must_use]
    pub const fn protocol(&self) -> u16 {
        self.record.protocol
    }

    /// The expected artifact hash.
    #[must_use]
    pub const fn digest(&self) -> Digest {
        self.record.sha256
    }

    /// The signed envelope to save for offline verification.
    #[must_use]
    pub fn evidence(&self) -> &[u8] {
        &self.evidence
    }

    /// The version and release number for display.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{} (release {})", self.version(), self.sequence())
    }

    /// The signed details to show before asking for consent.
    #[must_use]
    pub fn review(&self) -> String {
        format!(
            "{}\n{} channel · {}\nFeed {}\nSHA-256 {}",
            self.label(),
            self.record.channel.label(),
            self.record.target,
            self.record.feed,
            self.digest()
        )
    }

    /// Save the running desktop pair for offline rollback.
    ///
    /// # Errors
    ///
    /// Returns an error if the running package differs from the signed release.
    pub fn retain_tree(&self, origin: &Path, output: &Path) -> Result<()> {
        retain_pair(self.record.target, origin, output)?;
        self.verify_tree(output)
    }

    /// Verify the files of an installed desktop against the signed tree hash.
    ///
    /// # Errors
    ///
    /// Returns an error if a file or permission changed or cannot be read.
    pub fn verify_tree(&self, root: &Path) -> Result<()> {
        ensure!(
            Some(tree_digest(root)?) == self.record.tree,
            "The desktop and CLI files do not match the signed release"
        );
        validate_pair(self.record.target, root)
    }
}

/// The feed and trust root compiled into the package.
#[derive(Clone)]
pub struct Feed {
    base: Url,
    key: VerifyingKey,
    sequence: Sequence,
}

impl Feed {
    /// Maximum size of a signed release record in bytes.
    pub const MAX_RECORD_BYTES: u64 = 16 * 1024;

    /// Read the package's build configuration.
    ///
    /// # Errors
    ///
    /// Returns an error for an incomplete or invalid build configuration.
    pub fn packaged() -> Result<Option<Self>> {
        match (
            option_env!("KADE_RELEASE_FEED"),
            option_env!("KADE_RELEASE_KEY"),
            option_env!("KADE_RELEASE_SEQUENCE"),
        ) {
            (None, None, None) => Ok(None),
            (Some(base), Some(key), Some(sequence)) => {
                Self::pinned(base, key, sequence.parse()?).map(Some)
            }
            _ => bail!(
                "The package must set KADE_RELEASE_FEED, KADE_RELEASE_KEY, and KADE_RELEASE_SEQUENCE"
            ),
        }
    }

    /// Validate the URL and public key supplied by a distributor.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid feed URL or public key.
    pub fn pinned(base: &str, key: &str, sequence: Sequence) -> Result<Self> {
        let raw = decode_hex(key).context("Read the release public key")?;
        let key = VerifyingKey::from_bytes(&raw)?;
        ensure!(!key.is_weak(), "Invalid release public key");
        Ok(Self {
            base: base_url(base)?,
            key,
            sequence,
        })
    }

    /// The release number of the running package.
    #[must_use]
    pub const fn sequence(&self) -> Sequence {
        self.sequence
    }

    /// The configured feed location.
    #[must_use]
    pub const fn url(&self) -> &Url {
        &self.base
    }

    /// Identify the local installation for this trust root and seed release.
    #[must_use]
    pub fn installation_id(&self) -> String {
        use sha2::{Digest as _, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.key.as_bytes());
        hash.update(self.base.as_str().as_bytes());
        format!("signed-{}-{}", Digest::from_hash(hash), self.sequence)
    }

    /// Check a channel for the given target.
    ///
    /// # Errors
    ///
    /// Returns an error if the feed cannot be read or the offer fails verification.
    pub fn check(&self, channel: Channel, target: Target) -> Result<Option<Offer>> {
        let path = format!("{channel}/{target}.json", channel = channel.file_name());
        self.read(&path, Self::MAX_RECORD_BYTES)?
            .map(|bytes| {
                let offer = self.verify(target, &bytes)?;
                ensure!(
                    offer.record.channel == channel,
                    "The release channel does not match"
                );
                Ok(offer)
            })
            .transpose()
    }

    /// Read an immutable record for an existing release.
    ///
    /// # Errors
    ///
    /// Returns an error if the record is missing or fails verification.
    pub fn release(&self, sequence: Sequence, target: Target) -> Result<Offer> {
        let path = format!("releases/{sequence}/{target}.json");
        let bytes = self
            .read(&path, Self::MAX_RECORD_BYTES)?
            .context("The installed release record is missing")?;
        let offer = self.verify(target, &bytes)?;
        ensure!(
            offer.sequence() == sequence,
            "The installed release number does not match"
        );
        Ok(offer)
    }

    /// Verify a signed envelope without contacting the feed.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid evidence, signatures, or targets.
    pub fn verify(&self, target: Target, bytes: &[u8]) -> Result<Offer> {
        ensure!(
            bytes.len() as u64 <= Self::MAX_RECORD_BYTES,
            "The release record is too large"
        );
        let envelope: Envelope =
            serde_json::from_slice(bytes).context("Read the signed release envelope")?;
        let raw = decode_hex(&envelope.signature).context("Read the release signature")?;
        self.key
            .verify_strict(envelope.payload.as_bytes(), &Signature::from_bytes(&raw))
            .context("The release signature does not match the package key")?;

        let record: Record =
            serde_json::from_str(&envelope.payload).context("Read the signed release metadata")?;
        record.validate()?;
        ensure!(record.feed == self.base, "The release feed does not match");
        ensure!(record.target == target, "The release target does not match");
        Ok(Offer {
            record,
            evidence: bytes.to_vec(),
        })
    }

    /// Download the exact artifact described by a signed offer.
    ///
    /// # Errors
    ///
    /// Returns an error if the artifact is missing, too large, incomplete, or changed.
    pub fn download(&self, offer: &Offer) -> Result<VerifiedArtifact> {
        let offer = self.verify(offer.record.target, offer.evidence())?;
        let record = offer.record;
        let path = format!("artifacts/{}", record.sha256);
        let mut file = tempfile::tempfile()?;
        let copied = self
            .copy(&path, &mut file, record.bytes)?
            .context("The signed release artifact is missing")?;
        ensure!(
            copied == record.bytes,
            "The release artifact size does not match"
        );
        file.rewind()?;
        ensure!(
            Digest::read(&mut file)? == record.sha256,
            "The release artifact SHA-256 does not match"
        );
        file.rewind()?;
        Ok(VerifiedArtifact::new(file, record.target))
    }

    fn read(&self, path: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        Ok(self.copy(path, &mut bytes, limit)?.map(|_| bytes))
    }

    fn copy(&self, path: &str, output: &mut impl io::Write, limit: u64) -> Result<Option<u64>> {
        let url = self.base.join(path)?;
        let copied = if url.scheme() == "file" {
            let path = url
                .to_file_path()
                .map_err(|()| anyhow::anyhow!("Invalid local feed path"))?;
            let metadata = match path.symlink_metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            ensure!(
                metadata.is_file(),
                "The release feed requires a regular file"
            );
            io::copy(&mut File::open(path)?.take(limit + 1), output)?
        } else {
            let timeout = if limit == Self::MAX_RECORD_BYTES {
                Duration::from_secs(15)
            } else {
                Duration::from_mins(3)
            };
            let client = Client::builder()
                .https_only(true)
                .no_proxy()
                .redirect(Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(timeout)
                .build()?;
            let response = client
                .get(url.clone())
                .send()
                .with_context(|| format!("Read {url}"))?;
            if response.status() == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            ensure!(
                response.status() == StatusCode::OK,
                "The release feed must return HTTP 200"
            );
            io::copy(&mut response.take(limit + 1), output)?
        };
        ensure!(copied <= limit, "The release feed returned too many bytes");
        Ok(Some(copied))
    }
}

fn base_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).context("Read the release feed URL")?;
    ensure!(
        (url.scheme() == "https" && url.has_host()
            || url.scheme() == "file" && !url.has_host() && url.path().starts_with('/'))
            && url.path().ends_with('/')
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use an HTTPS or absolute file release feed URL ending in '/'"
    );
    Ok(url)
}

/// The distributor's inputs to create an unsigned release record.
pub struct Package {
    record: Record,
}

impl Package {
    /// Prepare metadata and write the artifact.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid inputs or if the artifact cannot be written.
    pub fn prepare(
        feed: &str,
        channel: Channel,
        target: Target,
        sequence: Sequence,
        version: Version,
        source: &Path,
        mut output: &File,
    ) -> Result<Self> {
        let feed = base_url(feed)?;
        let tree = pack(target, source, output)?;
        output.rewind()?;
        let record = Record {
            schema: SCHEMA,
            feed,
            channel,
            target,
            sequence,
            version,
            protocol: WORKSPACE_PROTOCOL,
            bytes: output.metadata()?.len(),
            sha256: Digest::read(output)?,
            tree,
        };
        record.validate()?;
        Ok(Self { record })
    }

    /// The name of the artifact in the feed.
    #[must_use]
    pub fn artifact_name(&self) -> String {
        self.record.sha256.to_string()
    }

    /// Write the exact bytes for the distributor to sign.
    ///
    /// # Errors
    ///
    /// Returns an error if the record cannot be written.
    pub fn write(&self, output: impl io::Write) -> Result<()> {
        Ok(serde_json::to_writer(output, &self.record)?)
    }
}

#[cfg(test)]
mod tests;
