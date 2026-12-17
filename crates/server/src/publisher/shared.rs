//! Owner-side host directory.

use super::{Error, Result, store};
use kade_protocol::shared::{
    HostEdit, HostEntry, InvalidHost, MAX_HOSTS, MAX_MESSAGE_BYTES, Request, Response,
};
use kade_transport::iroh::{EndpointId, OPEN_TIMEOUT, RecvStream, SendStream, address};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read as _};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::{task, time};

pub(super) struct Shared {
    path: PathBuf,
}

impl Shared {
    pub(super) const fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn request(&self, request: Request) -> Result<Response> {
        match request {
            Request::Hosts => Ok(Response::Hosts(self.hosts()?.into_values().collect())),
            Request::EditHosts { edits } => self.edit_hosts(edits),
        }
    }

    fn edit_hosts(&self, edits: Vec<HostEdit>) -> Result<Response> {
        store::update(&self.path, || {
            let mut hosts = self.hosts()?;
            let mut changed = false;

            for edit in edits {
                match edit {
                    HostEdit::Save(entry) => {
                        entry.validate(&address::public_id(entry.address())?)?;
                        if hosts.get(&entry.id) != Some(&entry) {
                            hosts.insert(entry.id.clone(), entry);
                            changed = true;
                        }
                    }
                    HostEdit::Forget { id } => {
                        let id: EndpointId = id.parse().map_err(address::Error::from)?;
                        changed |= hosts.remove(&id.to_string()).is_some();
                    }
                }
            }

            if hosts.len() > MAX_HOSTS {
                return Err(Error::HostsLimit);
            }
            Ok(changed.then_some(hosts))
        })?;

        Ok(Response::Saved)
    }

    fn hosts(&self) -> Result<BTreeMap<String, HostEntry>> {
        let Some(file) = kade_paths::open_private(&self.path).map_err(Error::Hosts)? else {
            return Ok(BTreeMap::new());
        };
        let mut bytes = Vec::new();
        file.take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(Error::Hosts)?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(Error::Hosts(ErrorKind::FileTooLarge.into()));
        }

        let hosts: BTreeMap<String, HostEntry> = serde_json::from_slice(&bytes)?;
        if hosts.len() > MAX_HOSTS {
            return Err(Error::HostsLimit);
        }
        for (id, entry) in &hosts {
            if id != &entry.id {
                return Err(InvalidHost::Id.into());
            }
            entry.validate(&address::public_id(entry.address())?)?;
        }
        Ok(hosts)
    }
}

pub(super) async fn serve(
    shared: Arc<Shared>,

    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    send.write_all(&[0]).await?;
    let data = time::timeout(OPEN_TIMEOUT, recv.read_bounded(MAX_MESSAGE_BYTES)).await??;
    let request = serde_json::from_slice(&data)?;

    let response = task::spawn_blocking(move || shared.request(request)).await?;
    let response = match response {
        Ok(response) => response,
        Err(error) => Response::Error(error.to_string()),
    };

    let data = serde_json::to_vec(&response)?;
    send.write_all(&data).await?;
    send.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::fs;

    #[test]
    fn a_saved_host_cannot_redirect_another_identity() -> Result<()> {
        use iroh::{EndpointAddr, SecretKey};
        let file = tempfile::NamedTempFile::new()?;
        let shared = Shared::new(file.path().into());
        let address = EndpointAddr::new(SecretKey::generate().public())
            .with_ip_addr(([127, 0, 0, 1], 8080).into());
        let entry = HostEntry {
            id: address.id.to_string(),
            name: "atlas".into(),
            route: Some(address::ticket(&address)?),
        };
        let other = SecretKey::generate().public().to_string();
        for (key, id) in [(other.clone(), entry.id.clone()), (other.clone(), other)] {
            let record = HostEntry {
                id,
                ..entry.clone()
            };
            fs::write(
                file.path(),
                serde_json::to_vec(&BTreeMap::from([(key, record)]))?,
            )?;
            shared.hosts().unwrap_err();
        }
        Ok(())
    }

    #[test]
    fn shared_directory_rejects_aliases_and_public_files() -> Result<()> {
        use std::os::unix::fs as unix;
        use std::os::unix::fs::PermissionsExt as _;

        let root = tempfile::tempdir()?;
        let path = root.path().join("hosts.json");
        let alias = root.path().join("shared.json");
        fs::write(&path, "{}")?;
        unix::symlink(&path, &alias)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

        Shared::new(alias).hosts().expect_err("Symbolic link");
        let shared = Shared::new(path.clone());
        assert_eq!(shared.hosts()?, BTreeMap::new());

        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        shared.hosts().expect_err("Group read access");

        Ok(())
    }
}
