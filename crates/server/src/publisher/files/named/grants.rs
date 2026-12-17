use super::{Error, STAGE_PREFIX, unix};
use kade_paths::transfer::merge::{self, DestinationAccess, Directory};
use kade_paths::transfer::open_copy_directory;
use kade_protocol::filesystem::CopyName;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A location the publisher owner selected for named uploads.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub enum WriteGrant {
    /// Name files or select an existing folder directly under this directory.
    Directory(PathBuf),
    /// Select any owned directory in this tree.
    Tree(PathBuf),
    /// Include owned directories and files writable by one of this account's groups.
    GroupTree(PathBuf),
}

/// The access that a named upload grant gives to the selected directory.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum WriteGrantKind {
    /// Allow writes at the root and to direct child directory destinations.
    Directory,
    /// Include owned directories below the root.
    Tree,
    /// Include owned entries writable by one of the account's groups.
    GroupTree,
}

impl WriteGrantKind {
    const fn access(self) -> DestinationAccess {
        match self {
            Self::Directory | Self::Tree => unix::GRANTED_ACCESS,
            Self::GroupTree => DestinationAccess::OwnerAndGroup,
        }
    }

    /// Apply this kind to an upload directory.
    #[must_use]
    pub const fn at(self, path: PathBuf) -> WriteGrant {
        match self {
            Self::Directory => WriteGrant::Directory(path),
            Self::Tree => WriteGrant::Tree(path),
            Self::GroupTree => WriteGrant::GroupTree(path),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::publisher) enum Lifetime {
    Session,
    Remembered,
}

/// The configured upload locations and their shared publication lock.
#[derive(Clone, Default)]
pub struct WriteGrants {
    roots: Arc<Mutex<Vec<ConfiguredGrant>>>,
    pub(super) publish: Arc<Mutex<()>>,
}

impl WriteGrants {
    /// Check all locations before an operator installs a new configuration.
    ///
    /// # Errors
    /// Rejects invalid, duplicate or unavailable directories.
    pub fn open(grants: impl IntoIterator<Item = WriteGrant>) -> io::Result<Self> {
        Self::configure(grants, Lifetime::Session, |path, error| {
            Err(io::Error::new(
                error.kind(),
                format!("{}: {error}", path.display()),
            ))
        })
    }

    /// Keep unavailable grants reserved and check them again on the next upload.
    ///
    /// # Errors
    /// Rejects invalid path syntax and duplicate grants.
    pub fn serve(
        grants: impl IntoIterator<Item = WriteGrant>,
        warn: impl FnMut(&Path, &io::Error),
    ) -> io::Result<Self> {
        Self::resume(grants, Lifetime::Session, warn)
    }

    pub(in crate::publisher) fn restore(
        grants: Vec<WriteGrant>,
        warn: impl FnMut(&Path, &io::Error),
    ) -> io::Result<Self> {
        Self::resume(grants, Lifetime::Remembered, warn)
    }

    fn resume(
        grants: impl IntoIterator<Item = WriteGrant>,
        lifetime: Lifetime,
        mut warn: impl FnMut(&Path, &io::Error),
    ) -> io::Result<Self> {
        Self::configure(grants, lifetime, |path, error| {
            warn(path, &error);
            Ok(())
        })
    }

    fn configure(
        grants: impl IntoIterator<Item = WriteGrant>,
        lifetime: Lifetime,
        mut unavailable: impl FnMut(&Path, io::Error) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut roots: Vec<ConfiguredGrant> = Vec::new();
        for grant in grants {
            let grant = Arc::new(grant.checked()?);
            if roots.iter().any(|root| root.grant.path() == grant.path()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Duplicate write directory",
                ));
            }
            if let Err(error) = grant.open() {
                unavailable(grant.path(), error)?;
            }
            roots.push(ConfiguredGrant { grant, lifetime });
        }
        Ok(Self {
            roots: Arc::new(Mutex::new(roots)),
            publish: Arc::default(),
        })
    }

    pub(in crate::publisher) fn allow(
        &self,
        grant: WriteGrant,
        lifetime: Lifetime,
        save: impl FnOnce(Vec<WriteGrant>) -> io::Result<()>,
    ) -> io::Result<()> {
        let grant = grant.checked()?;
        grant.open()?;
        let _publication = self.publish.lock().expect("write grant mutex");
        let mut roots = self.roots.lock().expect("write grant list mutex");
        let existing = roots
            .iter()
            .position(|root| root.grant.path() == grant.path());
        if let Some(index) = existing {
            let root = &roots[index];
            if root.grant.kind() != grant.kind() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Withdraw the existing grant before you change its kind",
                ));
            }
            if lifetime == Lifetime::Session || root.lifetime == Lifetime::Remembered {
                return Ok(());
            }
        }

        check_lifetimes(&roots, &grant, lifetime)?;
        if lifetime == Lifetime::Remembered {
            let mut remembered = remembered_except(&roots, grant.path());
            remembered.push(grant.clone());
            save(remembered)?;
        }
        if let Some(index) = existing {
            roots[index].lifetime = lifetime;
        } else {
            roots.push(ConfiguredGrant {
                grant: Arc::new(grant),
                lifetime,
            });
        }
        drop(roots);
        Ok(())
    }

    pub(in crate::publisher) fn list(&self) -> Vec<WriteGrant> {
        let mut grants: Vec<_> = self
            .roots
            .lock()
            .expect("write grant list mutex")
            .iter()
            .map(|root| root.grant.as_ref().clone())
            .collect();
        grants.sort_unstable_by(|left, right| left.path().cmp(right.path()));
        grants
    }

    pub(in crate::publisher) fn withdraw(
        &self,
        path: &Path,
        save: impl FnOnce(Vec<WriteGrant>) -> io::Result<()>,
    ) -> io::Result<()> {
        let path = WriteGrant::checked_path(path)?;
        let _publication = self.publish.lock().expect("write grant mutex");
        let mut roots = self.roots.lock().expect("write grant list mutex");
        if roots
            .iter()
            .any(|root| root.lifetime == Lifetime::Remembered && root.grant.path() == path)
        {
            save(remembered_except(&roots, &path))?;
        }
        roots.retain(|root| root.grant.path() != path);
        drop(roots);
        Ok(())
    }

    fn configured(&self, path: &Path) -> Option<Arc<WriteGrant>> {
        self.roots
            .lock()
            .expect("write grant list mutex")
            .iter()
            .filter(|root| path.starts_with(root.grant.path()))
            .max_by_key(|root| root.grant.path().as_os_str().len())
            .map(|root| Arc::clone(&root.grant))
    }

    pub(super) fn permits(&self, path: &Path, grant: &BoundGrant) -> bool {
        self.configured(path)
            .is_some_and(|root| Arc::ptr_eq(&root, &grant.root))
    }

    pub(super) fn select(&self, path: &Path) -> Result<BoundGrant, Error> {
        self.configured(path)
            .ok_or(Error::WriteGrant)?
            .bind()
            .map_err(Error::GrantUnavailable)
    }
}

struct ConfiguredGrant {
    grant: Arc<WriteGrant>,
    lifetime: Lifetime,
}

fn remembered_except(roots: &[ConfiguredGrant], path: &Path) -> Vec<WriteGrant> {
    roots
        .iter()
        .filter(|root| root.lifetime == Lifetime::Remembered && root.grant.path() != path)
        .map(|root| root.grant.as_ref().clone())
        .collect()
}

fn check_lifetimes(
    roots: &[ConfiguredGrant],
    grant: &WriteGrant,
    lifetime: Lifetime,
) -> io::Result<()> {
    let conflicts = roots.iter().any(|root| {
        let (remembered, temporary) = match (lifetime, root.lifetime) {
            (Lifetime::Session, Lifetime::Remembered) => (root.grant.as_ref(), grant),
            (Lifetime::Remembered, Lifetime::Session) => (grant, root.grant.as_ref()),
            _ => return false,
        };
        temporary.path() != remembered.path() && temporary.path().starts_with(remembered.path())
    });
    if conflicts {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "An inner grant must be remembered when an enclosing grant is remembered",
        ));
    }
    Ok(())
}

impl WriteGrant {
    /// Report this grant's access kind.
    #[must_use]
    pub const fn kind(&self) -> WriteGrantKind {
        match self {
            Self::Directory(_) => WriteGrantKind::Directory,
            Self::Tree(_) => WriteGrantKind::Tree,
            Self::GroupTree(_) => WriteGrantKind::GroupTree,
        }
    }

    /// Report the directory selected by the owner.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Directory(path) | Self::Tree(path) | Self::GroupTree(path) => path,
        }
    }

    pub(in crate::publisher) fn checked_path(path: &Path) -> io::Result<PathBuf> {
        unix::grant_path(path)
    }

    fn checked(self) -> io::Result<Self> {
        Ok(self.kind().at(Self::checked_path(self.path())?))
    }

    fn bind(self: &Arc<Self>) -> io::Result<BoundGrant> {
        Ok(BoundGrant {
            root: Arc::clone(self),
            handle: Arc::new(self.open()?),
        })
    }

    pub(super) fn open(&self) -> io::Result<Directory> {
        if self.kind() == WriteGrantKind::Directory {
            let directory = open_copy_directory(self.path())?;
            self.kind().access().check_replace_parent(&directory)?;
            return Ok(directory);
        }
        unix::open_root(self.path(), self.kind().access())
    }
}

pub(super) struct BoundGrant {
    root: Arc<WriteGrant>,
    handle: Arc<Directory>,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(super) struct UploadFolder {
    grant: WriteGrant,
    path: PathBuf,
}

impl UploadFolder {
    pub(super) fn reopen(self) -> Result<Arc<Directory>, Error> {
        let grant = Arc::new(self.grant.checked()?).bind()?;
        grant.open_at(&self.path)
    }
}

impl BoundGrant {
    pub(super) fn folder(&self, path: &Path) -> UploadFolder {
        UploadFolder {
            grant: self.root.as_ref().clone(),
            path: path.to_owned(),
        }
    }

    pub(super) fn access(&self) -> DestinationAccess {
        self.root.kind().access()
    }

    pub(super) fn is_root(&self, path: &Path) -> bool {
        self.root.path() == path
    }

    pub(super) fn parent(&self, path: &Path) -> Result<Arc<Directory>, Error> {
        if self.root.kind() == WriteGrantKind::Directory && !self.is_root(path) {
            return Err(Error::WriteTree);
        }
        self.open_at(path)
    }

    fn open_at(&self, directory: &Path) -> Result<Arc<Directory>, Error> {
        let suffix = directory
            .strip_prefix(self.root.path())
            .map_err(|_| Error::WriteGrant)?;
        let mut handle = Arc::clone(&self.handle);
        for component in suffix {
            let name = entry(component)?;
            handle = Arc::new(
                unix::open_child(&handle, name.as_ref(), self.access())?
                    .ok_or(Error::MissingDirectory)?,
            );
        }
        Ok(handle)
    }

    pub(super) fn check(&self, path: &Path, selected: &Directory) -> Result<(), Error> {
        let current = self.root.open()?;
        if !merge::same_directory(&self.handle, &current)?
            || !merge::same_directory(selected, self.open_at(path)?.as_ref())?
        {
            return Err(Error::GrantChanged);
        }
        Ok(())
    }
}

pub(super) fn entry(name: &OsStr) -> Result<&str, Error> {
    let name = CopyName::parse(name.to_str().ok_or(Error::InvalidDestination)?)?.as_str();
    if name.to_ascii_lowercase().starts_with(STAGE_PREFIX) {
        return Err(Error::InvalidDestination);
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::{Error, Lifetime, WriteGrant, WriteGrants};
    use anyhow::Result;
    use std::fs;

    #[test]
    fn a_narrower_or_reissued_grant_stops_an_earlier_upload() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let destination = root.join("out");
        fs::create_dir(&destination)?;
        let grants = WriteGrants::open([WriteGrant::Tree(root)])?;
        let before = grants.select(&destination)?;
        assert!(grants.permits(&destination, &before));
        let grant = || WriteGrant::Directory(destination.clone());
        grants.allow(grant(), Lifetime::Session, |_| Ok(()))?;
        assert!(!grants.permits(&destination, &before));
        let active = grants.select(&destination)?;
        grants.allow(grant(), Lifetime::Session, |_| Ok(()))?;
        assert!(grants.permits(&destination, &active));
        grants.withdraw(&destination, |_| Ok(()))?;
        grants.allow(grant(), Lifetime::Session, |_| Ok(()))?;
        assert!(!grants.permits(&destination, &active));
        Ok(())
    }

    #[test]
    fn a_rebuilt_directory_is_only_available_to_the_next_upload() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let path = root.join("build");
        let destination = path.join("out");
        fs::create_dir_all(&destination)?;
        let grants = WriteGrants::open([WriteGrant::Tree(path.clone())])?;
        let first = grants.select(&destination)?;
        let selected = first.parent(&destination)?;
        first.check(&destination, &selected)?;

        fs::rename(&path, root.join("backup"))?;
        fs::create_dir_all(&destination)?;
        assert!(matches!(
            first.check(&destination, &selected),
            Err(Error::GrantChanged)
        ));

        let next = grants.select(&destination)?;
        let current = next.parent(&destination)?;
        next.check(&destination, &current)?;
        fs::rename(&destination, path.join("previous"))?;
        fs::create_dir(&destination)?;
        assert!(matches!(
            next.check(&destination, &current),
            Err(Error::GrantChanged)
        ));
        Ok(())
    }
}
