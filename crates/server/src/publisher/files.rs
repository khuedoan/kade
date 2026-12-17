//! Receive uploads into a temporary directory and serve files or directory trees.

pub(super) mod named;
pub(super) mod selection;

use kade_paths::transfer::merge::PublishedEntries;
use kade_paths::transfer::{
    self, ArchivePolicy, Contents, CopyIssue, FileMetadata, LinkPolicy, MetadataPolicy,
    SourceLimits,
};
use kade_protocol::filesystem::{
    CopyAttributes, CopyLinks, CopyName, CopyPath, CopyPermissions, DIRECTORY_REPLY,
    DownloadHeader, DownloadMode, FileHeader, MAX_RECEIPT, TransferError, TransferLimit,
    UploadHeader, copy_path, host_path,
};
use kade_transport::iroh::transfer::{CopyTask, IDLE_TIMEOUT, PREPARE_TIMEOUT, send_download};
use kade_transport::iroh::{Error as StreamError, RecvStream, SendStream};
use std::borrow::Cow;
use std::fmt::Display;
use std::io;
use std::path::PathBuf;
use std::str::Utf8Error;
use tokio::task::JoinError;
use tokio::time;
use tokio::time::error::Elapsed;

const SOURCE_LIMITS: SourceLimits = SourceLimits {
    file: TransferLimit::File.bytes(),
    tree: TransferLimit::Tree.bytes(),
};

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error(transparent)]
    Transfer(#[from] TransferError),
    #[error("File transfer interrupted")]
    Stream(#[from] StreamError),
    #[error("File transfer canceled")]
    Canceled,
    #[error("File transfer timed out")]
    Timeout(#[from] Elapsed),
    #[error("Invalid file name")]
    Name(#[from] Utf8Error),
    #[error("Cannot access the host file. {0}{advice}", advice = upload_advice(.0))]
    Io(#[from] io::Error),
    #[error("A selected source directory is a symbolic link. Use --follow-parents to resolve it")]
    LinkedSource,
    #[error("Cannot prepare the file transfer")]
    Worker(#[from] JoinError),
    #[error("Host directory is not UTF-8")]
    Encoding,
    #[error("Upload path is too long")]
    Receipt,
    #[error("The publisher has no upload grant for this destination")]
    WriteGrant,
    #[error("Invalid upload destination name")]
    InvalidDestination,
    #[error("The granted upload folder is unavailable. {0}{advice}", advice = upload_advice(.0))]
    GrantUnavailable(io::Error),
    #[error("This destination is below the granted directory")]
    WriteTree,
    #[error("The upload destination must be an existing directory")]
    MissingDirectory,
    #[error("The destination directory or its grant changed during this upload")]
    GrantChanged,
    #[error("The remote destination already exists. {0}{advice}", advice = upload_advice(.0))]
    DestinationExists(io::Error),
    #[error("Two uploads have the same destination")]
    Duplicate,
    #[error("Cannot prepare destination {path:?}. {source}")]
    Publish { path: PathBuf, source: Box<Self> },
    #[error("Cannot publish {path:?}. {source}. The copy already published {} entries", published.get())]
    Commit {
        path: PathBuf,
        published: PublishedEntries,
        source: Box<Self>,
    },
    #[error("This service does not support that file request. Update Kade on both machines")]
    DownloadMode,
    #[error(
        "Invalid remote wildcard pattern. Use --literal to copy a path with wildcard characters"
    )]
    Pattern,
    #[error(
        "No files match the remote pattern. Use --literal to copy a path with wildcard characters"
    )]
    NoMatches,
    #[error("The remote pattern exceeds the selection limit")]
    SelectionLimit,
}

fn upload_advice(error: &io::Error) -> &'static str {
    match CopyIssue::find(error) {
        Some(CopyIssue::LinkedParent) => {
            ". Ask the publisher owner to grant the real directory path"
        }
        Some(CopyIssue::DifferentFile) => {
            ". Use --replace for files or -r --refresh for a recursive copy"
        }
        Some(CopyIssue::DifferentMember) => ". Use -r --refresh to update changed entries",
        _ => "",
    }
}

fn source_error(error: io::Error) -> Error {
    if CopyIssue::find(&error) == Some(CopyIssue::LinkedParent) {
        Error::LinkedSource
    } else {
        error.into()
    }
}

const fn metadata_policy(permissions: CopyPermissions) -> MetadataPolicy {
    match permissions {
        CopyPermissions::Private => MetadataPolicy::PrivateMode,
        CopyPermissions::PreserveMode => MetadataPolicy::PreserveMode,
    }
}

const fn archive_policy(attributes: CopyAttributes) -> ArchivePolicy {
    let links = match attributes.links {
        CopyLinks::Internal => LinkPolicy::Internal,
        CopyLinks::AllowExternal => LinkPolicy::AllowExternal,
    };
    ArchivePolicy::Copy(metadata_policy(attributes.permissions), links)
}

const fn copy_policy(mode: DownloadMode) -> Result<ArchivePolicy, Error> {
    match mode {
        DownloadMode::Read => Err(Error::DownloadMode),
        DownloadMode::Checked => Ok(ArchivePolicy::Private),
        DownloadMode::Copy(attributes) => Ok(archive_policy(attributes)),
    }
}

struct Upload {
    name: String,
    size: u64,
    contents: Contents,
}

async fn read_upload(recv: &mut RecvStream, archive: ArchivePolicy) -> Result<Upload, Error> {
    let mut header = [0; 10];
    time::timeout(PREPARE_TIMEOUT, recv.read_exact(&mut header)).await??;
    let UploadHeader {
        size,
        name_len,
        is_folder,
    } = UploadHeader::decode(header)?;
    let mut name = vec![0; name_len];
    time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut name)).await??;
    let name = CopyName::parse(str::from_utf8(&name)?)?.as_str();
    let name = name.to_owned();
    let policy = archive.file_metadata();
    let contents = if is_folder {
        Contents::Directory(archive)
    } else if policy == MetadataPolicy::Discard {
        Contents::File(None)
    } else {
        let mut bytes = [0; FileHeader::LEN];
        time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut bytes)).await??;
        let header = FileHeader::decode(bytes)?;
        Contents::File(Some(FileMetadata::from_wire(
            policy,
            header.mode(),
            header.modified_ns,
        )?))
    };
    Ok(Upload {
        name,
        size,
        contents,
    })
}

pub(super) async fn receive_download(
    mut send: SendStream,
    mut recv: RecvStream,
    preview: bool,
) -> Result<(), StreamError> {
    send.write_all(&[0]).await?;

    let source = tokio::select! {
        biased;
        _ = send.acknowledged() => return Ok(()),
        result = open_download(&mut recv, preview) => result,
    };
    match source {
        Ok(source) => {
            let (kind, metadata) = match source.contents() {
                Contents::File(metadata) => (0, metadata),
                Contents::Directory(_) => (DIRECTORY_REPLY, None),
            };
            send.write_all(&[kind]).await?;
            send.write_all(&source.size().to_be_bytes()).await?;
            if let Some(file) = metadata {
                let header = FileHeader::try_new(file.mode(), file.modified_ns)
                    .expect("paths validates ordinary permission bits");
                send.write_all(&header.encode()).await?;
            }
            send_download(source, send).await
        }
        Err(error) => send_error(&mut send, error).await,
    }
}

pub(super) async fn receive_download_check(
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<(), StreamError> {
    send.write_all(&[0]).await?;

    let result = tokio::select! {
        biased;
        _ = send.acknowledged() => return Ok(()),
        result = check_download(&mut recv) => result,
    };
    match result {
        Ok(size) => {
            send.write_all(&[0]).await?;
            send.write_all(&size.to_be_bytes()).await?;
            send.finish()
        }
        Err(error) => send_error(&mut send, error).await,
    }
}

fn resolve(request: CopyPath<'_>) -> Result<Cow<'_, str>, Error> {
    match request {
        CopyPath::Absolute(path) => Ok(Cow::Borrowed(path)),
        CopyPath::Home(relative) => {
            let home = kade_paths::home().map_err(io::Error::other)?;
            let prefix = named::receipt(&home)?;
            let path = format!("{}/{relative}", prefix.trim_end_matches('/'));
            copy_path(&path)?;
            Ok(Cow::Owned(path))
        }
    }
}

async fn open_download(recv: &mut RecvStream, preview: bool) -> Result<transfer::Source, Error> {
    let request = read_download_header(recv).await?;
    if (request.mode == DownloadMode::Read) != preview {
        return Err(Error::DownloadMode);
    }
    let root = download_path(recv, &request).await?;
    CopyTask::spawn(move |canceled| {
        if request.mode == DownloadMode::Read {
            let source = transfer::open(&root, false, u64::MAX, canceled).map_err(source_error)?;
            TransferLimit::Preview.validate(source.size())?;
            return Ok::<_, Error>(source);
        }
        transfer::open_checked(
            &root,
            request.recursive,
            SOURCE_LIMITS,
            copy_policy(request.mode)?,
            canceled,
        )
        .map_err(source_error)
    })
    .await?
}

async fn check_download(recv: &mut RecvStream) -> Result<u64, Error> {
    let request = read_download_header(recv).await?;
    let policy = copy_policy(request.mode)?;
    let root = download_path(recv, &request).await?;
    CopyTask::spawn(move |canceled| {
        transfer::check_copy_source(&root, request.recursive, SOURCE_LIMITS, policy, canceled)
            .map_err(source_error)
    })
    .await?
}

async fn read_download_header(recv: &mut RecvStream) -> Result<DownloadHeader, Error> {
    let mut header = [0; 2];
    time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut header)).await??;
    Ok(DownloadHeader::decode(header)?)
}

async fn download_path(recv: &mut RecvStream, request: &DownloadHeader) -> Result<PathBuf, Error> {
    let mut path = vec![0; request.path_len];
    time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut path)).await??;
    time::timeout(IDLE_TIMEOUT, recv.expect_end()).await??;
    let path = str::from_utf8(&path)?;
    let path = if request.mode == DownloadMode::Read {
        host_path(path)?;
        Cow::Borrowed(path)
    } else {
        resolve(CopyPath::parse(path)?)?
    };

    Ok(PathBuf::from(path.as_ref()))
}

async fn send_error(send: &mut SendStream, error: impl Display) -> Result<(), StreamError> {
    let message = error.to_string();
    let end = message.floor_char_boundary(MAX_RECEIPT - 1);

    send.write_all(&[1]).await?;
    send.write_all(&message.as_bytes()[..end]).await?;
    send.finish()
}
