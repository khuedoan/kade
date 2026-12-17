use super::{STAGE_PREFIX, StageOrigin, UploadFolder};
use kade_paths::transfer::merge::{Directory, RecoveryIdentity, StageRecovery};
use kade_transport::iroh::Signature;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const PREFIX: &str = "pending-";
const SIGNATURE_BYTES: usize = 64;
const MAX_RECORD: u64 = 64 * 1024;

#[derive(Deserialize, Serialize)]
struct Destination {
    location: UploadFolder,
    directory: RecoveryIdentity,
    record: RecoveryIdentity,
}

pub(super) struct Record {
    path: PathBuf,
    file: File,
    bytes: Vec<u8>,
}

fn message(name: &str, body: &[u8]) -> Vec<u8> {
    [
        b"kade:upload-folder:v1\0".as_slice(),
        name.as_bytes(),
        b"\0",
        body,
    ]
    .concat()
}

fn read(mut file: &File) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

impl Record {
    pub(super) fn create(
        workspace: &Path,
        location: UploadFolder,
        directory: &Directory,
        origin: &StageOrigin<'_>,
    ) -> io::Result<Self> {
        let name = format!("{STAGE_PREFIX}{PREFIX}{}", Uuid::new_v4().simple());
        let mut temp = tempfile::Builder::new()
            .prefix(&name)
            .rand_bytes(0)
            .tempfile_in(workspace)?;
        temp.as_file().try_lock()?;
        temp.as_file().set_len(SIGNATURE_BYTES as u64)?;

        let body = serde_json::to_vec(&Destination {
            location,
            directory: RecoveryIdentity::directory(directory)?,
            record: RecoveryIdentity::record(temp.as_file())?,
        })?;
        let signature = origin.0.sign(&message(&name, &body));
        let mut bytes = signature.to_bytes().to_vec();
        bytes.extend(body);
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        let (file, path) = temp.keep().map_err(|error| error.error)?;
        File::open(workspace)?.sync_all()?;
        Ok(Self { path, file, bytes })
    }

    pub(super) fn remove(&self) -> io::Result<()> {
        if let Some(named) = kade_paths::open_private(&self.path)?
            && RecoveryIdentity::record(&named)? == RecoveryIdentity::record(&self.file)?
            && read(&self.file)? == self.bytes
        {
            kade_paths::remove_state_file(&self.path)?;
        }
        Ok(())
    }

    fn recover(path: PathBuf, name: &str, origin: &StageOrigin<'_>) -> io::Result<()> {
        let Some(file) = kade_paths::open_private(&path)? else {
            return Ok(());
        };
        if file.try_lock().is_err() {
            return Ok(());
        }
        let bytes = read(&file)?;
        let Some((signature, body)) = bytes.split_first_chunk::<SIGNATURE_BYTES>() else {
            return Ok(());
        };
        if bytes.len() as u64 > MAX_RECORD
            || origin
                .0
                .public()
                .verify(&message(name, body), &Signature::from_bytes(signature))
                .is_err()
        {
            return Ok(());
        }

        let destination: Destination = serde_json::from_slice(body)?;
        if RecoveryIdentity::record(&file)? != destination.record {
            return Ok(());
        }
        let Ok(folder) = destination.location.reopen() else {
            return Ok(());
        };
        if RecoveryIdentity::directory(&folder)? == destination.directory
            && origin.recover(&folder) == StageRecovery::Complete
        {
            Self { path, file, bytes }.remove()?;
        }
        Ok(())
    }
}

pub(super) fn recover(workspace: &Path, origin: &StageOrigin<'_>) -> io::Result<()> {
    for entry in fs::read_dir(workspace)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name
            .strip_prefix(STAGE_PREFIX)
            .and_then(|s| s.strip_prefix(PREFIX))
        else {
            continue;
        };
        if id.len() == 32
            && id.bytes().all(|c| c.is_ascii_hexdigit())
            && let Err(error) = Record::recover(entry.path(), name, origin)
        {
            tracing::warn!(%error, "Cannot recover an interrupted upload");
        }
    }
    Ok(())
}
