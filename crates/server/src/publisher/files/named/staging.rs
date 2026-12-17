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
