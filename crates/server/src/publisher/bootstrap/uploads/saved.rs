use crate::publisher::{Result, WriteGrant};
use kade_transport::iroh::{EndpointId, identity};
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

pub(super) fn selected() -> Result<Option<PathBuf>> {
    let Some(key) = kade_paths::open_private(&kade_paths::identity()?)? else {
        return Ok(None);
    };
    drop(key);
    path(identity::device_id()?).map(Some)
}

pub(super) fn path(publisher: EndpointId) -> Result<PathBuf> {
    Ok(kade_paths::identity()?.with_file_name(format!("invitation-uploads-{publisher}.json")))
}

pub(super) fn load(path: &Path) -> Result<Vec<WriteGrant>> {
    let Some(file) = kade_paths::open_private(path)? else {
        return Ok(Vec::new());
    };
    Ok(serde_json::from_reader(BufReader::new(file))?)
}

pub(super) struct SavedUploads {
    path: PathBuf,
    _lock: File,
}

impl SavedUploads {
    pub(super) fn lock(path: PathBuf) -> Result<Self> {
        let lock = kade_paths::lock(&path.with_extension("lock")).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Cannot lock the invitation upload grants. {error}"),
            )
        })?;
        Ok(Self { path, _lock: lock })
    }

    pub(super) fn load(&self) -> Result<Vec<WriteGrant>> {
        load(&self.path)
    }

    pub(super) fn save(&self, grants: &[WriteGrant]) -> io::Result<()> {
        let _: Vec<WriteGrant> = self.load().map_err(io::Error::other)?;
        let sync = kade_paths::replace_private_committed(&self.path, |file| {
            serde_json::to_writer(file, grants)?;
            Ok(())
        })
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Cannot save the invitation upload grants. {error}"),
            )
        })?;
        if let Err(error) = sync {
            tracing::warn!(%error, "Cannot sync the invitation upload grant directory");
        }
        Ok(())
    }
}

pub(super) fn withdraw(path: &Path) -> Result<Vec<WriteGrant>> {
    let path = WriteGrant::checked_path(path)?;
    let Some(file) = selected()? else {
        return Ok(Vec::new());
    };
    let saved = SavedUploads::lock(file)?;
    let mut grants = saved.load()?;
    let before = grants.len();
    grants.retain(|grant| grant.path() != path);
    if grants.len() != before {
        saved.save(&grants)?;
    }
    Ok(grants)
}
