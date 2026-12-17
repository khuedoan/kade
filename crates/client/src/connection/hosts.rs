//! Local host records and the last confirmed directory of a chosen home host.

mod directory;

use self::directory::Directory;
use super::connect::Registration;
use super::{Client, ClientPool, PeerId};
use crate::{Error, Result};
use kade_protocol::names::{next_host_name, valid_host_name};
use kade_protocol::shared::{HostEdit, HostEntry, InvalidHost, Request, Response};
use kade_transport::iroh::address;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

const EXPLICIT_LABEL: &str = "\nfixed";

/// Identify a saved host and the directory that supplied it.
#[derive(Clone, PartialEq, Eq)]
pub struct HostKey {
    id: PeerId,
    home: Option<Arc<str>>,
}

impl HostKey {
    /// The public key of the remote host.
    #[must_use]
    pub const fn id(&self) -> &PeerId {
        &self.id
    }

    /// True if this record came from a home host.
    #[must_use]
    pub const fn is_shared(&self) -> bool {
        self.home.is_some()
    }

    fn filename(&self) -> String {
        format!("{}.host", self.id)
    }
}

/// A saved identity with a name and an optional private route.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedHost {
    /// Identity and origin of this record.
    pub key: HostKey,
    /// Display name.
    pub label: String,
    route: Option<String>,
    explicit_label: bool,
}

impl SavedHost {
    /// Make a local record without retaining an invitation.
    ///
    /// # Errors
    /// Rejects an invitation, a malformed address or an invalid display name.
    pub fn try_new(address: String, label: String) -> Result<Self> {
        if !valid_host_name(&label) {
            return Err(InvalidHost::Name.into());
        }
        let id = PeerId::from_address(&address)?;
        Ok(Self {
            route: (!address::is_host_key(&address)).then_some(address),
            explicit_label: true,
            key: HostKey { id, home: None },
            label,
        })
    }

    fn into_entry(self) -> HostEntry {
        HostEntry {
            id: self.key.id.to_string(),
            name: self.label,
            route: self.route,
        }
    }

    /// True if reconnecting requires resolving the public key.
    #[must_use]
    pub(super) const fn requires_discovery(&self) -> bool {
        self.route.is_none()
    }

    /// Resolve this record to its private route or public key.
    ///
    /// # Errors
    /// Return a malformed route or host identity.
    pub fn destination(&self) -> Result<super::Destination> {
        self.address().parse()
    }

    /// The stored route or the public key for discovery.
    #[must_use]
    pub(super) fn address(&self) -> &str {
        self.route.as_deref().unwrap_or(self.key.id.as_str())
    }
}

fn save_file(directory: &Path, name: &str, contents: &[u8]) -> Result<()> {
    kade_paths::replace_private(&directory.join(name), |file| file.write_all(contents))?;
    Ok(())
}

fn read_record(path: &Path) -> Result<SavedHost> {
    let limit = address::MAX_TICKET_LEN + 1 + 64 + EXPLICIT_LABEL.len();
    let bytes = kade_paths::read_private(path, limit as u64)?
        .ok_or_else(|| io::Error::from(ErrorKind::NotFound))?;
    let record = str::from_utf8(&bytes)?;
    let (address, name) = record.split_once('\n').ok_or(InvalidHost::Name)?;
    let label = name.strip_suffix(EXPLICIT_LABEL);
    let mut host = SavedHost::try_new(address.to_owned(), label.unwrap_or(name).to_owned())?;
    host.explicit_label = label.is_some();
    Ok(host)
}

fn write_record(directory: &Path, host: &SavedHost) -> Result<()> {
    let suffix = if host.explicit_label {
        EXPLICIT_LABEL
    } else {
        ""
    };
    save_file(
        directory,
        &host.key.filename(),
        format!("{}\n{}{suffix}", host.address(), host.label).as_bytes(),
    )
}

fn local_hosts(dir: &Path) -> Result<Vec<SavedHost>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut hosts = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "host")
            && entry.file_type()?.is_file()
            && let Ok(host) = read_record(&path)
            && path
                .file_stem()
                .is_some_and(|stem| stem == host.key.id.as_str())
        {
            hosts.push(host);
        }
    }

    Ok(hosts)
}

fn read_home(dir: &Path) -> Result<Option<String>> {
    let Some(bytes) = kade_paths::read_private(&dir.join("home"), address::MAX_TICKET_LEN as u64)?
    else {
        return Ok(None);
    };
    let value = str::from_utf8(&bytes)?;
    address::public_id(value)?;
    Ok(Some(value.to_owned()))
}

/// Read local and cached shared hosts. A local record takes precedence.
///
/// # Errors
/// Fails if a directory cannot be read.
pub fn list() -> Result<Vec<SavedHost>> {
    let dir = kade_paths::hosts()?;
    let home = read_home(&dir)?;
    let mut hosts = visible(&dir, home.as_deref())?;
    hosts.sort_unstable_by(|a, b| a.label.cmp(&b.label).then_with(|| a.key.id.cmp(&b.key.id)));
    Ok(hosts)
}

fn visible(dir: &Path, home: Option<&str>) -> Result<Vec<SavedHost>> {
    let mut hosts = local_hosts(dir)?;
    if let Some(home) = home {
        let mut shared = Directory::read(dir, home)?.resolved(home);
        shared.retain(|host| !hosts.iter().any(|entry| entry.key.id == host.key.id));
        hosts.extend(shared);
    }
    Ok(hosts)
}

/// Resolve a saved key or a case-insensitive label. Local labels take precedence.
///
/// # Errors
/// Fails if the label matches multiple hosts from the same directory.
pub fn resolve<'a>(hosts: &'a [SavedHost], reference: &str) -> io::Result<Option<&'a SavedHost>> {
    if let Ok(id) = reference.parse::<PeerId>() {
        return Ok(hosts.iter().find(|host| host.key.id == id));
    }

    let reference = reference.to_lowercase();
    let matching = || {
        hosts
            .iter()
            .filter(|host| host.label.to_lowercase() == reference)
    };
    let mut local = matching().filter(|host| !host.key.is_shared());
    let mut shared = matching().filter(|host| host.key.is_shared());
    let (first, second) = local.next().map_or_else(
        || (shared.next(), shared.next()),
        |host| (Some(host), local.next()),
    );
    if second.is_some() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Several hosts have this label. Use a host public key",
        ));
    }
    Ok(first)
}

/// A label that can select a saved host from the command line.
#[derive(Clone, PartialEq, Eq)]
pub struct HostLabel(String);

impl HostLabel {
    /// The text of the label.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for HostLabel {
    type Err = Error;

    fn from_str(label: &str) -> Result<Self> {
        if !valid_host_name(label) || label != label.trim() {
            return Err(InvalidHost::Name.into());
        }
        check_reserved_label(label)?;
        if label.starts_with("account:") {
            return Err(
                io::Error::new(ErrorKind::InvalidInput, "This host label is reserved").into(),
            );
        }
        Ok(Self(label.to_owned()))
    }
}

fn check_reserved_label(label: &str) -> Result<()> {
    if label.eq_ignore_ascii_case("local")
        || address::contains_ticket(label)
        || address::is_host_key(label)
        || label.starts_with("unix://")
    {
        return Err(io::Error::new(ErrorKind::InvalidInput, "This host label is reserved").into());
    }
    Ok(())
}

fn check_label(hosts: &[SavedHost], label: &str, id: &PeerId) -> Result<()> {
    check_reserved_label(label)?;
    let folded = label.to_lowercase();
    if hosts
        .iter()
        .any(|host| host.key.id() != id && host.label.to_lowercase() == folded)
    {
        return Err(
            io::Error::new(ErrorKind::AlreadyExists, "A host already uses this label").into(),
        );
    }
    Ok(())
}

/// Update the automatic label of a local host. A late update cannot create a record.
///
/// # Errors
/// Fails if the name is invalid or the update cannot be saved.
pub fn update_name(id: &PeerId, name: &str) -> Result<()> {
    if !valid_host_name(name) {
        return Err(InvalidHost::Name.into());
    }
    update_local_name(&kade_paths::hosts()?, id, name)
}

fn update_local_name(dir: &Path, id: &PeerId, name: &str) -> Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
    let path = dir.join(format!("{id}.host"));
    if path.try_exists()? {
        let mut host = read_record(&path)?;
        if host.key.id() == id && !host.explicit_label && host.label != name {
            name.clone_into(&mut host.label);
            write_record(dir, &host)?;
        }
    }
    Ok(())
}

/// Remove one record from its original directory, even when offline.
///
/// # Errors
/// Fails if the home changed or the edit cannot be saved.
pub fn forget(key: &HostKey) -> Result<()> {
    let dir = kade_paths::hosts()?;
    if let Some(home) = &key.home {
        Directory::update(&dir, home, |saved| {
            saved.queue(HostEdit::Forget {
                id: key.id.to_string(),
            });
        })
    } else {
        let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
        kade_paths::remove_state_file(&dir.join(key.filename()))?;
        Ok(())
    }
}

fn lock_sync(dir: &Path) -> Result<File> {
    kade_paths::private_directory(dir)?;
    Ok(kade_paths::wait_for_lock(&dir.join(".sync-lock"))?)
}

impl Client {
    fn saved_address(&self) -> Result<String> {
        Ok(address::ticket(self.route.address())?)
    }

    pub(super) fn remember(&self, registration: Registration) -> Result<String> {
        let (address, label) = match registration {
            Registration::Saved(name) => return Ok(name),
            Registration::Ssh(label) => (
                address::ticket_with_hints(self.route.address(), &self.hints)?,
                label,
            ),
            Registration::Address => (self.saved_address()?, None),
        };
        let dir = kade_paths::hosts()?;
        kade_paths::private_directory(&dir)?;
        let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
        let hosts = if label.is_some() {
            let home = read_home(&dir)?;
            visible(&dir, home.as_deref())?
        } else {
            local_hosts(&dir)?
        };
        let id = self.target_id();
        let existing = hosts
            .iter()
            .find(|host| !host.key.is_shared() && host.key.id() == id);
        if let Some(host) = existing
            && host.address() == address
            && label
                .as_ref()
                .is_none_or(|label| host.explicit_label && host.label == label.0)
        {
            return Ok(host.label.clone());
        }

        let explicit_label = label.is_some() || existing.is_some_and(|host| host.explicit_label);
        let label = if let Some(label) = label {
            check_label(&hosts, label.as_str(), id)?;
            label.0
        } else {
            existing.map_or_else(
                || next_host_name(hosts.iter().map(|host| host.label.as_str())),
                |host| host.label.clone(),
            )
        };
        let mut host = SavedHost::try_new(address, label)?;
        host.explicit_label = explicit_label;
        write_record(&dir, &host)?;
        Ok(host.label)
    }

    fn directory(&self) -> Result<Vec<HostEntry>> {
        match self.shared(&Request::Hosts)? {
            Response::Hosts(entries) => Ok(entries),
            _ => Err(Error::UnexpectedReply),
        }
    }

    /// Select this home only after its directory has been saved.
    ///
    /// # Errors
    /// Fails if the directory cannot be read from this host or saved locally.
    pub fn choose_home(&self) -> Result<()> {
        let home = self.saved_address()?;
        let dir = kade_paths::hosts()?;
        let _sync = lock_sync(&dir)?;
        let entries = self.directory()?;
        let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
        let mut saved = Directory::read(&dir, &home)?;
        saved.confirm(entries, &[]);
        saved.save(&dir, &home)?;
        save_file(&dir, "home", home.as_bytes())
    }
}

/// The local edit is durable in both cases.
pub enum Share {
    /// The home host confirmed the change.
    Synced,
    /// The next refresh will retry this change.
    Pending(Error),
}

impl ClientPool {
    /// Save a new host in the selected home, or on this device.
    ///
    /// # Errors
    /// Reject an existing identity, a conflicting label, or a failed local write.
    pub fn add_host(&self, host: SavedHost, local: bool) -> Result<Share> {
        let dir = kade_paths::hosts()?;
        kade_paths::private_directory(&dir)?;
        let home = {
            let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
            let home = read_home(&dir)?;
            let hosts = visible(&dir, home.as_deref())?;
            if hosts.iter().any(|existing| existing.key.id == host.key.id) {
                return Err(
                    io::Error::new(ErrorKind::AlreadyExists, "This host is already saved").into(),
                );
            }
            check_label(&hosts, &host.label, host.key.id())?;
            let Some(home) = home.filter(|_| !local) else {
                write_record(&dir, &host)?;
                return Ok(Share::Synced);
            };
            let mut saved = Directory::current(&dir, &home)?;
            saved.queue(HostEdit::Save(host.into_entry()));
            saved.save(&dir, &home)?;
            home
        };
        Ok(self.sync_edit(&dir, &home))
    }

    /// Edit a host in its original directory. A new route must identify the same host.
    ///
    /// # Errors
    /// Reject a missing entry, a different identity, a conflicting label, or a failed write.
    pub fn edit_host(
        &self,
        key: &HostKey,
        label: Option<&str>,
        address: Option<&str>,
    ) -> Result<Share> {
        let dir = kade_paths::hosts()?;
        let home = {
            let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
            let home = read_home(&dir)?;
            let hosts = visible(&dir, home.as_deref())?;
            let existing = hosts.iter().find(|host| host.key == *key).ok_or_else(|| {
                io::Error::new(ErrorKind::NotFound, "Saved host changed or was removed")
            })?;
            let mut host = SavedHost::try_new(
                address.unwrap_or_else(|| existing.address()).to_owned(),
                label.unwrap_or(&existing.label).to_owned(),
            )?;
            if host.key.id != key.id {
                return Err(InvalidHost::Id.into());
            }
            if label.is_some() && host.label != existing.label {
                check_label(&hosts, &host.label, key.id())?;
            }

            let Some(home) = &key.home else {
                host.explicit_label = label.is_some() || existing.explicit_label;
                write_record(&dir, &host)?;
                return Ok(Share::Synced);
            };
            let mut saved = Directory::current(&dir, home)?;
            saved.queue(HostEdit::Save(host.into_entry()));
            saved.save(&dir, home)?;
            home
        };
        Ok(self.sync_edit(&dir, home))
    }

    /// Remove a host from its original directory and send a shared edit when available.
    ///
    /// # Errors
    /// Fails if the home changed or the edit cannot be saved.
    pub fn remove_host(&self, key: &HostKey) -> Result<Share> {
        forget(key)?;
        Ok(match &key.home {
            Some(home) => self.sync_edit(&kade_paths::hosts()?, home),
            None => Share::Synced,
        })
    }

    fn sync_edit(&self, dir: &Path, home: &str) -> Share {
        match self.sync(dir, home) {
            Ok(()) => Share::Synced,
            Err(error) => Share::Pending(error),
        }
    }

    /// Share a machine with the selected home host. Device grants stay local.
    ///
    /// # Errors
    /// Fails if there is no home host or the local edit cannot be saved.
    pub fn share_host(&self, client: &Client, label: String) -> Result<Share> {
        let dir = kade_paths::hosts()?;
        let home = read_home(&dir)?.ok_or(Error::NoHome)?;
        let host = SavedHost::try_new(client.saved_address()?, label)?;
        {
            let _lock = kade_paths::wait_for_lock(&dir.join(".lock"))?;
            let mut saved = Directory::current(&dir, &home)?;
            let path = dir.join(host.key.filename());
            saved.queue(HostEdit::Save(host.into_entry()));
            saved.save(&dir, &home)?;
            kade_paths::remove_state_file(&path)?;
        }
        Ok(self.sync_edit(&dir, &home))
    }

    /// Deliver pending edits, then list the confirmed directory and any newer edits.
    ///
    /// # Errors
    /// Fails if the home host is unavailable or its directory cannot be saved.
    pub fn refresh_hosts(&self) -> Result<Vec<SavedHost>> {
        let dir = kade_paths::hosts()?;
        if let Some(home) = read_home(&dir)? {
            self.sync(&dir, &home)?;
        }
        list()
    }

    fn sync(&self, dir: &Path, home: &str) -> Result<()> {
        let _lock = lock_sync(dir)?;
        let edits = Directory::current(dir, home)?.edits;
        let client = self.client(home)?;
        if !edits.is_empty() {
            client.shared(&Request::EditHosts {
                edits: edits.clone(),
            })?;
        }
        let entries = client.directory()?;
        Directory::update(dir, home, |saved| saved.confirm(entries, &edits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn public_hosts_need_only_a_name_and_key() -> Result<()> {
        let id = "5866666666666666666666666666666666666666666666666666666666666666";
        let mut host = SavedHost::try_new(id.into(), "Atlas".into())?;
        host.explicit_label = false;
        let dir = tempfile::tempdir()?;
        write_record(dir.path(), &host)?;
        let path = dir.path().join(format!("{id}.host"));
        assert_eq!(fs::read_to_string(&path)?, format!("{id}\nAtlas"));
        assert!(read_record(&path)? == host);
        let entry = read_record(&path)?.into_entry();
        let json = serde_json::to_value(&entry)?;
        assert_eq!(json, serde_json::json!({"id": id, "name": "Atlas"}));
        let saved: HostEntry = serde_json::from_value(json)?;
        saved.validate(&address::public_id(saved.address())?)?;
        assert_eq!(saved.address(), id);
        host.label = "Iroh · 012345AbCd".into();
        host.explicit_label = true;
        write_record(dir.path(), &host)?;
        assert!(read_record(&path)? == host);
        fs::write(&path, id)?;
        assert!(read_record(&path).is_err());
        Ok(())
    }

    #[test]
    fn reported_hostnames_update_automatic_labels_and_preserve_explicit_labels() -> Result<()> {
        let id = "5866666666666666666666666666666666666666666666666666666666666666";
        let dir = tempfile::tempdir()?;
        let mut host = SavedHost::try_new(id.into(), "Studio".into())?;
        let path = dir.path().join(host.key.filename());

        write_record(dir.path(), &host)?;
        update_local_name(dir.path(), host.key.id(), "Reported")?;
        assert_eq!(read_record(&path)?.label, "Studio");

        host.explicit_label = false;
        write_record(dir.path(), &host)?;
        update_local_name(dir.path(), host.key.id(), "Reported")?;
        assert_eq!(read_record(&path)?.label, "Reported");
        Ok(())
    }

    #[test]
    fn reopening_a_saved_host_keeps_its_route_policy() -> Result<()> {
        use iroh::{EndpointAddr, SecretKey};
        use kade_transport::iroh::Device;

        let key = SecretKey::generate().public();
        let direct = EndpointAddr::new(key).with_ip_addr(([127, 0, 0, 1], 7777).into());
        let pool = ClientPool::with_device(Arc::new(Device::try_new(SecretKey::generate())?));
        for address in [key.to_string(), address::ticket(&direct)?] {
            let saved = SavedHost::try_new(address.clone(), "Office".into())?;
            let host = pool.reopen(&saved)?;
            let client = host.remote_client().unwrap();
            assert_eq!(client.target_id(), saved.key.id());
            assert_eq!(client.saved_address()?, address);
        }

        pool.close();
        let saved = SavedHost::try_new(key.to_string(), "Office".into())?;
        assert!(pool.reopen(&saved).is_err());
        Ok(())
    }

    #[test]
    fn invalid_keys_do_not_reach_a_host_file() {
        for id in ["../local", "a/b", "", "kadepair1.invalid"] {
            id.parse::<PeerId>().unwrap_err();
            assert!(SavedHost::try_new(id.into(), "Laptop".into()).is_err());
        }
    }

    #[test]
    fn a_late_edit_cannot_change_another_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let selected = "5866666666666666666666666666666666666666666666666666666666666666";
        save_file(dir.path(), "home", selected.as_bytes())?;
        let stale = "14361b133182ce7aa97ddf22370a7fe436446e30323f3ec0c7a2ea4cd95c58da";
        assert!(matches!(
            Directory::update(dir.path(), stale, |_| panic!("stale home")),
            Err(Error::HomeChanged)
        ));
        assert!(!dir.path().join(format!("shared-{stale}.json")).exists());
        Ok(())
    }
}
