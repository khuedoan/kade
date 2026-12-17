use super::super::{archive_policy, resolve};
use super::grants::{BoundGrant, UploadFolder, WriteGrants, entry};
use super::{Error, STAGE_PREFIX, Upload, read_upload, unix};
use kade_paths::transfer::merge::{
    self, DestinationAccess, Directory, EntryType, Prepared, Publication, Stage, Staged,
};
use kade_paths::transfer::{ArchivePolicy, Contents};
use kade_protocol::filesystem::{
    CopyAttributes, CopyKey, CopyLayout, CopyPath, MAX_RECEIPT, NamedUploadHeader, TransferError,
    UploadBatchHeader, UploadKind, WriteMode,
};
use kade_transport::iroh::transfer::{IDLE_TIMEOUT, PREPARE_TIMEOUT};
use kade_transport::iroh::{EndpointId, RecvStream};
use sha2::{Digest as _, Sha256};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::path::{self, Path, PathBuf};
use std::sync::Arc;
use tokio::time;

impl WriteGrants {
    fn target(
        &self,
        path: &str,
        header: &NamedUploadHeader,
        attributes: CopyAttributes,
        items: usize,
    ) -> Result<Destination, Error> {
        let path = PathBuf::from(resolve(CopyPath::parse(path)?)?.as_ref());
        if items > 1 && header.layout != CopyLayout::Directory {
            return Err(TransferError::Batch.into());
        }
        let grant = self.select(&path)?;
        if grant.is_root(&path) {
            if header.layout == CopyLayout::Exact {
                return Err(Error::InvalidDestination);
            }
            let handle = grant.parent(&path)?;
            return Ok(Destination::granted(
                path,
                handle,
                None,
                grant,
                header.mode,
                attributes,
            ));
        }

        let parent = path.parent().ok_or(Error::WriteGrant)?;
        let handle = grant.parent(parent)?;
        let name = entry(path.file_name().ok_or(Error::WriteGrant)?)?;
        if header.layout != CopyLayout::Exact
            && (header.mode != WriteMode::ReplaceFile || header.layout == CopyLayout::Directory)
            && matches!(
                merge::existing(&handle, name.as_ref())?,
                Some(EntryType::Directory)
            )
        {
            let child = unix::open_child(&handle, name.as_ref(), grant.access())?
                .ok_or(Error::MissingDirectory)?;
            return Ok(Destination::granted(
                path,
                Arc::new(child),
                None,
                grant,
                header.mode,
                attributes,
            ));
        }
        if header.layout == CopyLayout::Directory {
            return Err(Error::MissingDirectory);
        }
        Ok(Destination::granted(
            parent.to_owned(),
            handle,
            Some(name.to_owned()),
            grant,
            header.mode,
            attributes,
        ))
    }
}

enum Layout {
    Granted {
        name: Option<String>,
        grant: BoundGrant,
        mode: WriteMode,
        attributes: CopyAttributes,
    },
    Private,
    Keyed {
        peer: EndpointId,
        mode: WriteMode,
        attributes: CopyAttributes,
    },
}

pub(super) struct Destination {
    root: PathBuf,
    handle: Arc<Directory>,
    layout: Layout,
}

impl Destination {
    const fn granted(
        root: PathBuf,
        handle: Arc<Directory>,
        name: Option<String>,
        grant: BoundGrant,
        mode: WriteMode,
        attributes: CopyAttributes,
    ) -> Self {
        Self {
            root,
            handle,
            layout: Layout::Granted {
                name,
                grant,
                mode,
                attributes,
            },
        }
    }

    pub(super) async fn read(
        grants: &WriteGrants,
        workspace: &Path,
        peer: EndpointId,
        recv: &mut RecvStream,
    ) -> Result<(Self, usize), Error> {
        let mut bytes = [0; 3];
        time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut bytes)).await??;
        let UploadBatchHeader { items, kind } = UploadBatchHeader::decode(bytes)?;
        let destination = match kind {
            UploadKind::Named(attributes) => {
                time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut bytes)).await??;
                let header = NamedUploadHeader::decode(bytes)?;
                let mut path = vec![0; header.path_len];
                time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut path)).await??;
                grants.target(str::from_utf8(&path)?, &header, attributes, items)?
            }
            UploadKind::Private => {
                let root = path::absolute(workspace)?;
                let handle = Arc::new(unix::open_workspace(&root)?);
                Self {
                    root,
                    handle,
                    layout: Layout::Private,
                }
            }
            UploadKind::Keyed { mode, attributes } => {
                let root = kade_paths::canonicalize(workspace)?;
                let handle = Arc::new(unix::open_root(&root, unix::PRIVATE_ACCESS)?);
                Self {
                    root,
                    handle,
                    layout: Layout::Keyed {
                        peer,
                        mode,
                        attributes,
                    },
                }
            }
        };
        Ok((destination, items))
    }

    pub(super) const fn handle(&self) -> &Arc<Directory> {
        &self.handle
    }

    pub(super) fn named_folder(&self) -> Option<UploadFolder> {
        match &self.layout {
            Layout::Granted { grant, .. } => Some(grant.folder(&self.root)),
            Layout::Private | Layout::Keyed { .. } => None,
        }
    }

    pub(super) fn check_grant(&self, grants: &WriteGrants) -> Result<(), Error> {
        if let Layout::Granted { grant, .. } = &self.layout
            && !grants.permits(&self.root, grant)
        {
            return Err(Error::GrantChanged);
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<(), Error> {
        let opened = match self.layout {
            Layout::Private => unix::open_workspace(&self.root)?,
            Layout::Keyed { .. } => unix::open_root(&self.root, unix::PRIVATE_ACCESS)?,
            Layout::Granted { ref grant, .. } => return grant.check(&self.root, &self.handle),
        };
        if !merge::same_directory(&self.handle, &opened)? {
            return Err(Error::GrantChanged);
        }
        Ok(())
    }

    pub(super) async fn item(
        &self,
        stage: &Stage,
        recv: &mut RecvStream,
    ) -> Result<(Target, Upload), Error> {
        let parent = match self.layout {
            Layout::Granted { ref grant, .. } => Parent::Root(grant.access()),
            Layout::Private => {
                let staged = stage.name().to_str().ok_or(Error::Receipt)?;
                let suffix = staged.strip_prefix(STAGE_PREFIX).ok_or(Error::Receipt)?;
                Parent::Fresh(format!("file-{suffix}"))
            }
            Layout::Keyed { peer, .. } => {
                let mut key = CopyKey([0; 32]);
                time::timeout(PREPARE_TIMEOUT, recv.read_exact(&mut key.0)).await??;
                let mut hash = Sha256::new();
                hash.update(peer.as_bytes());
                hash.update(key.0);
                Parent::Keyed(format!(
                    "{STAGE_PREFIX}{}",
                    data_encoding::HEXLOWER.encode(&hash.finalize())
                ))
            }
        };
        let policy = match self.layout {
            Layout::Private => ArchivePolicy::Private,
            Layout::Keyed { attributes, .. } | Layout::Granted { attributes, .. } => {
                archive_policy(attributes)
            }
        };
        let upload = read_upload(recv, policy).await?;
        let (name, mode) = match &self.layout {
            Layout::Granted { name, mode, .. } => {
                let name = name.as_deref().unwrap_or(&upload.name);
                if name.to_ascii_lowercase().starts_with(STAGE_PREFIX) {
                    return Err(Error::InvalidDestination);
                }
                (name, *mode)
            }
            Layout::Private => (upload.name.as_str(), WriteMode::New),
            Layout::Keyed { mode, .. } => (upload.name.as_str(), *mode),
        };
        if mode == WriteMode::ReplaceFile && matches!(upload.contents, Contents::Directory(_)) {
            return Err(TransferError::Replace.into());
        }

        let path = match &parent {
            Parent::Root(_) => self.root.join(name),
            Parent::Fresh(folder) | Parent::Keyed(folder) => self.root.join(folder).join(name),
        };
        let receipt = unix::receipt(&path)?;
        if receipt.len() >= MAX_RECEIPT {
            return Err(Error::Receipt);
        }
        Ok((
            Target {
                name: name.into(),
                parent,
                mode,
                receipt,
            },
            upload,
        ))
    }
}

enum Parent {
    Root(DestinationAccess),
    Fresh(String),
    Keyed(String),
}

pub(super) struct Target {
    pub(super) name: OsString,
    parent: Parent,
    mode: WriteMode,
    pub(super) receipt: String,
}

impl Target {
    pub(super) fn reserved_name(&self) -> &OsStr {
        match &self.parent {
            Parent::Root(_) => &self.name,
            Parent::Fresh(folder) | Parent::Keyed(folder) => OsStr::new(folder),
        }
    }

    pub(super) fn prepare(
        &self,
        root: &Arc<Directory>,
        staged: Staged,
        canceled: &impl Fn() -> bool,
    ) -> Result<Ready, Error> {
        let keyed = if let Parent::Keyed(folder) = &self.parent {
            unix::open_child(root, OsStr::new(folder), unix::PRIVATE_ACCESS)?
                .map(|directory| (folder.clone(), Arc::new(directory)))
        } else {
            None
        };
        let (directory, name, staged, mode) = match (&self.parent, &keyed) {
            (Parent::Root(_), _) => (Arc::clone(root), self.name.clone(), staged, self.mode),
            (_, Some((_, directory))) => {
                (Arc::clone(directory), self.name.clone(), staged, self.mode)
            }
            (Parent::Fresh(folder) | Parent::Keyed(folder), None) => (
                Arc::clone(root),
                folder.into(),
                staged.wrap(&self.name, canceled)?,
                WriteMode::New,
            ),
        };
        let publication = match mode {
            WriteMode::New => Publication::Create,
            WriteMode::ReplaceFile => Publication::ReplaceFile,
            WriteMode::Reconcile => Publication::Reconcile,
            WriteMode::Refresh => Publication::Refresh,
        };
        let access = match self.parent {
            Parent::Root(access) => access,
            Parent::Keyed(_) | Parent::Fresh(_) => unix::PRIVATE_ACCESS,
        };
        let prepared = staged
            .prepare(directory, name, publication, access, canceled)
            .map_err(publish_error)?;
        Ok(Ready { prepared, keyed })
    }
}

pub(super) fn publish_error(error: io::Error) -> Error {
    if error.kind() == ErrorKind::AlreadyExists {
        Error::DestinationExists(error)
    } else {
        error.into()
    }
}

pub(super) struct Ready {
    pub(super) prepared: Prepared,
    keyed: Option<(String, Arc<Directory>)>,
}

impl Ready {
    pub(super) fn check(&self, root: &Directory) -> Result<(), Error> {
        if let Some((name, expected)) = &self.keyed {
            let current = unix::open_child(root, OsStr::new(name), unix::PRIVATE_ACCESS)?
                .ok_or(Error::GrantChanged)?;
            if !merge::same_directory(&current, expected)? {
                return Err(Error::GrantChanged);
            }
        }
        Ok(())
    }
}
