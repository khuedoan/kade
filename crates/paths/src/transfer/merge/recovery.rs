use super::stage::StageDirectory;
use super::unix::{self, identity, names};
use super::{DestinationAccess, Directory, EntryType, Identity, Stage, existing};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

#[cfg(target_os = "macos")]
mod darwin;

pub(super) const MARKER: &str = ".kade-copy-owner";
const SIGNATURE_BYTES: usize = 64;

/// A recovery record shared by all stages of one upload.
pub trait StageRecord: Send + Sync {
    /// Keep the record for a later recovery attempt if any stage could not be removed.
    fn cleanup_failed(&self, error: io::Error);
}

impl Stage {
    /// Create a stage with proof of ownership before it can receive any payload.
    ///
    /// # Errors
    /// Fails if the stage or its ownership record cannot be created.
    pub fn create_owned(
        parent: &Arc<Directory>,
        prefix: &str,
        access: DestinationAccess,
        record: Option<Arc<dyn StageRecord>>,
        sign: impl FnOnce(&[u8]) -> [u8; SIGNATURE_BYTES],
    ) -> io::Result<Self> {
        let mut stage = StageDirectory::create(parent, prefix)?;
        stage.record = record;
        let directory = stage.directory();
        access.check(directory)?;
        let mut marker = unix::create_stage_file(directory, MARKER)?;
        marker.try_lock()?;

        // On FAT32 and exFAT, an empty file has a different index until its first allocation.
        marker.set_len(SIGNATURE_BYTES as u64)?;
        let proof = Volume::open(parent)?.proof(parent, directory, stage.name(), &marker)?;
        marker.write_all(&sign(&proof))?;
        marker.sync_all()?;
        directory.sync_all()?;
        parent.sync_all()?;
        stage.lease = Some(marker);
        Ok(Self::from_directory(stage))
    }
}

/// Whether a receiver can retire its record of this destination.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum StageRecovery {
    /// No owned stage needs another attempt.
    Complete,
    /// A lease, an access error or an unverified marker prevented cleanup.
    Pending,
}

/// Remove abandoned stages whose ownership proof matches this destination and publisher.
///
/// # Errors
/// Returns a directory read error or the first error during removal of an owned stage.
pub fn recover_stages(
    parent: &Directory,
    prefix: &str,
    access: DestinationAccess,
    verify: impl Fn(&[u8], &[u8; SIGNATURE_BYTES]) -> bool,
) -> io::Result<StageRecovery> {
    let mut outcome = StageRecovery::Complete;
    let mut failure = None;
    let volume = Volume::open(parent)?;
    for name in names(parent)? {
        let name = name?;
        let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(prefix)) else {
            continue;
        };
        if suffix.len() != super::stage::STAGE_SUFFIX_LEN
            || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            continue;
        }
        let Ok(stage) = unix::open_stage_for_recovery(parent, &name) else {
            if !matches!(existing(parent, &name), Ok(None | Some(EntryType::File))) {
                outcome = StageRecovery::Pending;
            }
            continue;
        };
        if access.check(&stage).is_err() {
            if !matches!(existing(&stage, OsStr::new(MARKER)), Ok(None)) {
                outcome = StageRecovery::Pending;
            }
            continue;
        }
        let marker = match unix::open_stage_marker(&stage, MARKER) {
            Ok(marker) => marker,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    outcome = StageRecovery::Pending;
                }
                continue;
            }
        };
        let mut bytes = Vec::with_capacity(SIGNATURE_BYTES + 1);
        if (&marker)
            .take((SIGNATURE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .is_err()
        {
            outcome = StageRecovery::Pending;
            continue;
        }
        let Ok(signature) = bytes.as_slice().try_into() else {
            outcome = StageRecovery::Pending;
            continue;
        };
        let proof = volume.proof(parent, &stage, &name, &marker)?;
        let owned = verify(&proof, signature)
            || volume.uuid.is_some()
                && verify(
                    &volume.by_device().proof(parent, &stage, &name, &marker)?,
                    signature,
                );
        if !owned {
            outcome = StageRecovery::Pending;
            continue;
        }
        if marker.try_lock().is_err() {
            outcome = StageRecovery::Pending;
            continue;
        }
        if let Err(error) = unix::remove_stage(parent, &name, &stage, Some(marker))
            && failure.is_none()
        {
            failure = Some(error);
        }
    }
    failure.map_or(Ok(outcome), Err)
}

/// The volume, file index and available creation time of an upload recovery object.
#[derive(serde::Deserialize, serde::Serialize, Eq, PartialEq)]
pub struct RecoveryIdentity(Vec<u8>);

impl RecoveryIdentity {
    /// Identify an open destination directory.
    ///
    /// # Errors
    /// Fails if the filesystem cannot identify this directory.
    pub fn directory(directory: &Directory) -> io::Result<Self> {
        Self::read(directory)
    }

    /// Identify the only link to a regular recovery record.
    ///
    /// # Errors
    /// Fails if the file has another name or lacks a filesystem identity.
    pub fn record(file: &File) -> io::Result<Self> {
        let single = {
            use std::os::unix::fs::MetadataExt as _;
            file.metadata()?.nlink() == 1
        };
        if !single || !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Self::read(file)
    }

    fn read(file: &File) -> io::Result<Self> {
        let mut bytes = Vec::new();
        Volume::open(file)?.append(file, &mut bytes)?;
        Ok(Self(bytes))
    }
}

struct Volume {
    device: u64,
    uuid: Option<[u8; 16]>,
}

impl Volume {
    fn open(file: &File) -> io::Result<Self> {
        Ok(Self {
            device: identity(file)?.0,
            #[cfg(target_os = "macos")]
            uuid: darwin::volume_uuid(file),
            #[cfg(not(target_os = "macos"))]
            uuid: None,
        })
    }

    const fn by_device(&self) -> Self {
        Self {
            device: self.device,
            uuid: None,
        }
    }

    fn append(&self, file: &File, proof: &mut Vec<u8>) -> io::Result<()> {
        let Identity(device, index) = identity(file)?;
        if device != self.device {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match self.uuid {
            Some(uuid) => proof.extend(uuid),
            None => proof.extend(device.to_be_bytes()),
        }
        proof.extend(index.to_be_bytes());
        let created = file
            .metadata()?
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        proof.push(u8::from(created.is_some()));
        proof.extend(created.unwrap_or_default().as_nanos().to_be_bytes());
        Ok(())
    }

    fn proof(
        &self,
        parent: &Directory,
        stage: &Directory,
        name: &OsStr,
        marker: &File,
    ) -> io::Result<Vec<u8>> {
        let name = name.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let mut proof = Vec::new();
        for file in [parent, stage, marker] {
            self.append(file, &mut proof)?;
        }
        proof.extend(name.bytes());
        Ok(proof)
    }
}
