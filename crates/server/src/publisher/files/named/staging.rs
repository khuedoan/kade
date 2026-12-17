mod record;

use super::grants::UploadFolder;
use super::{Destination, Error, STAGE_PREFIX, WriteGrants, unix};
use kade_paths::transfer::merge::{
    DestinationAccess, Directory, Stage, StageRecord, StageRecovery, recover_stages,
};
use kade_transport::iroh::{SecretKey, Signature};
use record::Record;
use std::io;
use std::path::{self, Path};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::task;

const NAMED_STAGE: DestinationAccess = if cfg!(target_os = "linux") {
    unix::GRANTED_ACCESS
} else {
    unix::PRIVATE_ACCESS
};

pub(super) struct Staging {
    key: SecretKey,
    folder: Arc<Directory>,
    grant_record: Option<Arc<dyn StageRecord>>,
}

struct Pending {
    record: Record,
    failed: AtomicBool,
}

impl StageRecord for Pending {
    fn cleanup_failed(&self, error: io::Error) {
        if !self.failed.swap(true, Ordering::Relaxed) {
            tracing::warn!(%error, "Cannot remove an upload stage");
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !*self.failed.get_mut()
            && let Err(error) = self.record.remove()
        {
            tracing::warn!(%error, "Cannot retire the upload record");
        }
    }
}

pub(super) enum Payloads {
    Shared(Stage),
    PerItem(Arc<Staging>),
}

impl Payloads {
    pub(super) async fn item(&self, index: usize) -> Result<Arc<Stage>, Error> {
        let stage = match self {
            Self::Shared(stage) => stage.batch_item(index),
            Self::PerItem(staging) => staging.allocate().await?,
        };
        Ok(Arc::new(stage))
    }
}

impl Staging {
    pub(super) async fn for_upload(
        destination: &Destination,
        workspace: &Path,
        identity: &SecretKey,
    ) -> Result<Arc<Self>, Error> {
        let folder = Arc::clone(destination.handle());
        let location = destination.named_folder();
        let workspace = workspace.to_owned();
        let key = identity.clone();
        let batch =
            task::spawn_blocking(move || Self::begin(&workspace, folder, location, key)).await??;
        Ok(Arc::new(batch))
    }

    fn begin(
        workspace: &Path,
        folder: Arc<Directory>,
        named: Option<UploadFolder>,
        key: SecretKey,
    ) -> io::Result<Self> {
        let origin = StageOrigin(&key);
        origin.recover(&folder);
        let grant_record = named
            .map(|location| Record::create(workspace, location, &folder, &origin))
            .transpose()?
            .map(|record| {
                Arc::new(Pending {
                    record,
                    failed: AtomicBool::new(false),
                }) as Arc<dyn StageRecord>
            });
        Ok(Self {
            key,
            folder,
            grant_record,
        })
    }

    pub(super) async fn payloads(self: Arc<Self>, count: usize) -> Result<Payloads, Error> {
        if count > 1 && self.grant_record.is_some() {
            Ok(Payloads::Shared(self.allocate().await?))
        } else {
            Ok(Payloads::PerItem(self))
        }
    }

    pub(super) async fn allocate(self: &Arc<Self>) -> Result<Stage, Error> {
        let batch = Arc::clone(self);
        Ok(task::spawn_blocking(move || batch.create()).await??)
    }

    fn create(&self) -> io::Result<Stage> {
        Stage::create_owned(
            &self.folder,
            STAGE_PREFIX,
            if self.grant_record.is_some() {
                NAMED_STAGE
            } else {
                unix::PRIVATE_ACCESS
            },
            self.grant_record.clone(),
            |proof| self.key.sign(&message(proof)).to_bytes(),
        )
    }
}

struct StageOrigin<'a>(&'a SecretKey);

impl StageOrigin<'_> {
    fn recover(&self, folder: &Directory) -> StageRecovery {
        let publisher = self.0.public();
        let result = recover_stages(folder, STAGE_PREFIX, NAMED_STAGE, |proof, bytes| {
            publisher
                .verify(&message(proof), &Signature::from_bytes(bytes))
                .is_ok()
        });
        result.unwrap_or_else(|error| {
            tracing::warn!(%error, "Cannot remove interrupted upload staging");
            StageRecovery::Pending
        })
    }
}

fn message(proof: &[u8]) -> Vec<u8> {
    [b"kade:upload-stage:v1\0".as_slice(), proof].concat()
}

pub(in crate::publisher) fn recover(workspace: &Path, grants: &WriteGrants, identity: &SecretKey) {
    let origin = StageOrigin(identity);
    if let Ok(folder) = path::absolute(workspace).and_then(|path| unix::open_workspace(&path)) {
        origin.recover(&folder);
        if let Err(error) = record::recover(workspace, &origin) {
            tracing::warn!(%error, "Cannot read interrupted upload records");
        }
    }
    for grant in grants.list() {
        if let Ok(folder) = grant.open() {
            origin.recover(&folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{StageOrigin, Staging, WriteGrants, recover, unix};
    use crate::publisher::files::named::WriteGrant;
    use anyhow::Result;
    use kade_transport::iroh::SecretKey;
    use std::fs;
    use std::io::Write as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::sync::Arc;

    #[tokio::test]
    async fn a_canceled_upload_retires_its_record_after_the_last_stage() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let workspace = root.join("workspace");
        kade_paths::private_directory(&workspace)?;
        let target = root.join("target");
        fs::create_dir(&target)?;
        let grants = WriteGrants::open([WriteGrant::Directory(target.clone())])?;
        let grant = grants.select(&target)?;
        let key = SecretKey::generate();
        let batch = Staging::begin(
            &workspace,
            grant.parent(&target)?,
            Some(grant.folder(&target)),
            key.clone(),
        )?;
        let batch = Arc::new(batch);
        let names = batch.allocate().await?;
        let payloads = batch.payloads(2).await?;
        let first = payloads.item(0).await?;
        let extracting = payloads.item(1).await?;
        first.payload()?.write_all(b"complete")?;
        extracting.payload()?.write_all(b"partial")?;
        let path = target.join(extracting.name());
        let record = fs::read_dir(&workspace)?.next().unwrap()?.path();

        drop(names);
        drop(first);
        drop(payloads);
        recover(&workspace, &grants, &key);
        assert!(record.is_file());
        assert!(path.is_dir());

        drop(extracting);
        assert!(!path.try_exists()?);
        assert!(!record.try_exists()?);
        Ok(())
    }

    #[test]
    fn restart_keeps_the_record_until_the_original_stage_can_be_removed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let workspace = root.join("workspace");
        kade_paths::private_directory(&workspace)?;
        let target = root.join("grant/build/output");
        fs::create_dir_all(&target)?;
        let grants = WriteGrants::open([WriteGrant::Tree(root.join("grant"))])?;
        let grant = grants.select(&target)?;
        let key = SecretKey::generate();
        let batch = Staging::begin(
            &workspace,
            grant.parent(&target)?,
            Some(grant.folder(&target)),
            key.clone(),
        )?;
        let stage = batch.create()?;
        let path = target.join(stage.name());
        stage.payload()?.write_all(b"partial")?;
        drop(batch);
        let record = fs::read_dir(&workspace)?.next().unwrap()?.path();
        let expired = WriteGrants::default();
        recover(&workspace, &expired, &key);
        assert!(record.is_file());
        assert_eq!(fs::read(path.join("payload"))?, b"partial");

        let moved = root.join("moved");
        fs::rename(&path, &moved)?;
        drop(stage);
        fs::rename(&moved, &path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        recover(&workspace, &expired, &key);
        assert!(record.is_file());
        assert!(path.is_dir());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;

        let marker = path.join(".kade-copy-owner");
        fs::rename(&marker, &moved)?;
        for size in [64, 0, 63, 65] {
            fs::write(&marker, vec![0; size])?;
            fs::set_permissions(&marker, fs::Permissions::from_mode(0o600))?;
            recover(&workspace, &expired, &key);
            assert!(record.is_file(), "lost record with {size}-byte marker");
            assert_eq!(fs::read(path.join("payload"))?, b"partial");
        }
        fs::remove_file(&marker)?;
        symlink(&moved, &marker)?;
        recover(&workspace, &expired, &key);
        assert!(record.is_file());
        assert!(marker.is_symlink());
        fs::rename(&moved, &marker)?;

        fs::rename(&record, &moved)?;
        fs::copy(&moved, &record)?;
        recover(&workspace, &grants, &key);
        assert!(record.is_file());
        assert!(path.is_dir());
        fs::rename(&moved, &record)?;
        let unrelated = target.join(".kade-copy-0123456789abcdef");
        fs::write(&unrelated, b"keep")?;
        recover(&workspace, &expired, &key);
        assert_eq!(fs::read(unrelated)?, b"keep");
        assert!(!path.exists());
        assert!(!record.exists());
        Ok(())
    }

    #[test]
    fn recovery_requires_an_idle_stage_with_the_original_owner_and_folder() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let target = root.join("target");
        let unrelated = root.join("unrelated");
        fs::create_dir(&target)?;
        fs::create_dir(&unrelated)?;
        let directory = Arc::new(unix::open_workspace(&target)?);
        let other = unix::open_workspace(&unrelated)?;
        let owner = SecretKey::generate();
        let origin = StageOrigin(&owner);
        let stage = Staging::begin(&root, Arc::clone(&directory), None, owner.clone())?.create()?;
        let name = stage.name().to_owned();
        let path = target.join(&name);
        stage.payload()?.write_all(b"pending upload")?;
        let locked = path.join("locked");
        fs::create_dir(&locked)?;
        fs::write(locked.join("entry"), b"tree member")?;
        fs::set_permissions(locked, fs::Permissions::from_mode(0o000))?;
        let explicit = target.join("existing");
        fs::write(&explicit, b"keep bytes")?;
        fs::set_permissions(&explicit, fs::Permissions::from_mode(0o640))?;
        symlink(&explicit, path.join("outside"))?;

        origin.recover(&directory);
        assert_eq!(fs::read(path.join("payload"))?, b"pending upload");

        let moved = unrelated.join(&name);
        fs::rename(&path, &moved)?;
        drop(stage);
        origin.recover(&other);
        assert!(moved.is_dir());

        fs::create_dir(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        fs::copy(
            moved.join(".kade-copy-owner"),
            path.join(".kade-copy-owner"),
        )?;
        fs::write(path.join("user-file"), b"keep this too")?;
        origin.recover(&directory);
        assert_eq!(fs::read(path.join("user-file"))?, b"keep this too");

        fs::rename(&path, unrelated.join("user-directory"))?;
        symlink(&moved, &path)?;
        origin.recover(&directory);
        assert!(path.symlink_metadata()?.is_symlink());
        assert!(moved.is_dir());

        fs::remove_file(&path)?;
        fs::rename(moved, &path)?;
        StageOrigin(&SecretKey::generate()).recover(&directory);
        assert!(path.is_dir());
        origin.recover(&directory);
        assert!(!path.exists());
        assert_eq!(fs::read(&explicit)?, b"keep bytes");
        assert_eq!(explicit.metadata()?.permissions().mode() & 0o777, 0o640);
        Ok(())
    }
}
