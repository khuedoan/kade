//! Discover and stop foreground forwards owned by this account.

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use tokio::time::{self, Duration};
use uuid::Uuid;

const CHECK_INTERVAL: Duration = Duration::from_millis(100);
const DESCRIPTION_LIMIT: u64 = 4096;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) struct ForwardId(Uuid);

impl FromStr for ForwardId {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let id = Uuid::parse_str(value).context("Use the full ID from kade forward list")?;
        ensure!(
            id.to_string() == value,
            "Use the full ID from kade forward list"
        );
        Ok(Self(id))
    }
}

impl fmt::Display for ForwardId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) enum Direction {
    Local,
    Host,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Local => "Local",
            Self::Host => "Host",
        })
    }
}

#[derive(Deserialize, Serialize)]
pub(super) struct ForwardInfo {
    pub(super) direction: Direction,
    pub(super) listener: String,
    pub(super) destination: String,
    pub(super) host: String,
}

pub(super) struct Registry(PathBuf);

impl Registry {
    pub(super) fn open() -> Result<Self> {
        let directory = kade_paths::state()?.join("forwards");
        kade_paths::private_directory(&directory)?;
        Ok(Self(directory))
    }

    pub(super) fn register(&self, info: &ForwardInfo) -> Result<Registration> {
        let directory = self.0.join(Uuid::new_v4().to_string());
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let lock = kade_paths::lock(&directory.join("owner"))?;
        let registration = Registration {
            directory,
            _lock: lock,
        };
        let data = serde_json::to_vec(info)?;
        kade_paths::install_private(&registration.directory.join("forward"), &data)?;
        Ok(registration)
    }

    pub(super) fn list(&self) -> Result<Vec<(ForwardId, ForwardInfo)>> {
        let mut forwards = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok())
            else {
                continue;
            };
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let directory = entry.path();
            let Some(lock) = kade_paths::open_private(&directory.join("owner"))? else {
                continue;
            };
            if stopped(&lock)? {
                remove_registration(&directory);
                continue;
            }
            if let Some(data) =
                kade_paths::read_private(&directory.join("forward"), DESCRIPTION_LIMIT)?
            {
                forwards.push((id, serde_json::from_slice(&data)?));
            }
        }
        forwards.sort_unstable_by_key(|(id, _)| *id);
        Ok(forwards)
    }

    pub(super) async fn close(&self, ids: Vec<ForwardId>) -> Result<()> {
        let mut unique = HashSet::new();
        let mut forwards = Vec::new();
        for id in ids {
            ensure!(unique.insert(id), "Duplicate forward ID {id}");
            let directory = self.0.join(id.to_string());
            kade_paths::check_private_directory(&directory)
                .with_context(|| format!("Cannot find active forward {id}"))?;
            let lock = kade_paths::open_private(&directory.join("owner"))?
                .with_context(|| format!("No active forward with ID {id}"))?;
            if stopped(&lock)? {
                bail!("No active forward with ID {id}");
            }
            forwards.push((id, directory, lock));
        }

        for (id, directory, _) in &forwards {
            remove_description(directory).with_context(|| format!("Cannot stop forward {id}"))?;
        }
        for (id, _, lock) in &forwards {
            time::timeout(Duration::from_secs(25), async {
                while !stopped(lock)? {
                    time::sleep(CHECK_INTERVAL).await;
                }
                Ok::<_, io::Error>(())
            })
            .await
            .with_context(|| format!("Forward {id} did not stop in time"))??;
        }
        Ok(())
    }
}

pub(super) struct Registration {
    directory: PathBuf,
    _lock: File,
}

impl Registration {
    pub(super) async fn stopping(&self) -> io::Result<()> {
        let path = self.directory.join("forward");
        loop {
            if !path.try_exists()? {
                return Ok(());
            }
            time::sleep(CHECK_INTERVAL).await;
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        remove_registration(&self.directory);
    }
}

fn stopped(lock: &File) -> io::Result<bool> {
    match lock.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn remove_description(directory: &Path) -> io::Result<()> {
    match fs::remove_file(directory.join("forward")) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn remove_registration(directory: &Path) {
    let removed = remove_description(directory)
        .and_then(|()| fs::remove_file(directory.join("owner")))
        .and_then(|()| fs::remove_dir(directory));
    if let Err(error) = removed
        && error.kind() != ErrorKind::NotFound
    {
        tracing::debug!(kind = ?error.kind(), "Cannot remove the foreground forward record");
    }
}
