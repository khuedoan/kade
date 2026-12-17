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
