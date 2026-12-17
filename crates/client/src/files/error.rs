use crate::Error as ClientError;
use crate::connection::PeerId;
use kade_paths::transfer::display_control;
use kade_paths::transfer::merge::PublishedEntries;
use kade_protocol::filesystem::{TransferError, UploadFailure};
use kade_transport::iroh;
use std::num::TryFromIntError;
use std::path::PathBuf;
use std::str::Utf8Error;
use std::{fmt, io, result};
use tokio::task::JoinError;
use tokio::time::error::Elapsed;

/// An upload, download or preview failed.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// Refuse an empty or unbounded list before starting any transfers.
    #[error("Select between 1 and {limit} files", limit = super::MAX_BATCH_ITEMS)]
    BatchSize,
    /// The host could not open the transfer service.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// The host refused the copy service before receiving a request.
    #[error(
        "The host does not support this copy protocol for {operation}. Update Kade on host {peer}"
    )]
    CopyService {
        /// The publisher that refused admission.
        peer: PeerId,
        /// The service that the copy requested.
        operation: &'static str,
    },
    /// The stream failed or closed before the transfer completed.
    #[error(transparent)]
    Transport(iroh::Error),
    /// The host could not read the source after it accepted the download.
    #[error("A source file changed or the host could not read it. Check the source host log")]
    DownloadSource,
    /// A local file or folder could not be read or written.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A name, path or size exceeds the transfer limits.
    #[error(transparent)]
    Transfer(#[from] TransferError),
    /// A length is outside the supported range.
    #[error("Invalid transfer length")]
    Size(#[from] TryFromIntError),
    /// An entry or response contains an invalid UTF-8 path.
    #[error("Expected a UTF-8 path")]
    Encoding(#[from] Utf8Error),
    /// The host did not return the download header.
    #[error("Timed out waiting for the download response")]
    Idle(#[from] Elapsed),
    /// The service or upload receipt did not arrive by the deadline.
    #[error("{0}")]
    Timeout(&'static str, #[source] Elapsed),
    /// The host refused the transfer.
    #[error("{}", ReplyText(.0))]
    Rejected(String),
    /// The publisher rejected the batch before publication.
    #[error("{}", ReplyText(.0))]
    UploadRejected(String),
    /// The publisher identified the destination change that stopped publication.
    #[error(
        "Cannot publish {:?}. {}{}",
        .0.entry(),
        .0.reason(),
        Published(.0.published()),
    )]
    UploadCommit(UploadFailure),
    /// The publisher may have started publication before the receipt was lost.
    #[error(
        "Cannot confirm the upload. The destination may have changed. Repeat the copy to check"
    )]
    UploadUnconfirmed(#[source] Box<Self>),
    /// The client could not prepare or publish a destination.
    #[error("Cannot publish {path:?}{}", Published(published.get()))]
    DownloadPublication {
        /// The destination that failed.
        path: PathBuf,
        /// Entries already published in this batch.
        published: PublishedEntries,
        /// The cause of the failure.
        source: Box<Self>,
    },
    /// The peer sent an invalid receipt or destination.
    #[error("Invalid Kade upload receipt")]
    UploadReceipt,
    /// The peer sent an unknown download status.
    #[error("Invalid Kade download response")]
    DownloadResponse,
    /// The caller stopped a transfer.
    #[error("{0} canceled")]
    Canceled(&'static str),
    /// An upload requires a regular file.
    #[error("Choose a regular file or use recursive mode for a directory")]
    File,
    /// A file worker stopped before completing the transfer.
    #[error("Could not complete the file transfer")]
    Worker(#[from] JoinError),
    /// Filesystem blocks accept paths under the captured root only.
    #[error("Use a relative path under the filesystem block root")]
    BlockPath,
    /// Only machine path copies can keep Unix permissions.
    #[error("Preserving file permissions requires a machine path copy")]
    PreserveMode,
    /// This transfer does not accept approval for links outside a copied tree.
    #[error("Use --allow-external-links with an ordinary recursive copy")]
    ExternalLinks,
    /// The destination has no parent folder.
    #[error("Choose a local destination file")]
    Destination,
    /// Two items would be written to the same destination.
    #[error("Two files have the same destination")]
    Duplicate,
    /// One batch publishes into one destination directory or publisher target.
    #[error("Choose one destination for the copy batch")]
    BatchDestination,
    /// An existing file occupies the download path.
    #[error("The local file already exists")]
    Exists,
    /// Replacement requires regular files and a named destination.
    #[error("A new private drop has no earlier file to replace")]
    Replace,
}

pub(super) type Result<T> = result::Result<T, FileError>;

impl From<iroh::Error> for FileError {
    fn from(error: iroh::Error) -> Self {
        if error.download_source_failed() {
            Self::DownloadSource
        } else {
            Self::Transport(error)
        }
    }
}

struct ReplyText<'a>(&'a str);

impl fmt::Display for ReplyText<'_> {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        for ch in self.0.chars() {
            if display_control(ch) {
                write!(fmt, "{}", ch.escape_debug())?;
            } else {
                write!(fmt, "{ch}")?;
            }
        }
        Ok(())
    }
}

struct Published(u32);

impl fmt::Display for Published {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => Ok(()),
            1 => {
                fmt.write_str(". The destination is partly updated. 1 entry was already published")
            }
            count => write!(
                fmt,
                ". The destination is partly updated. {count} entries were already published"
            ),
        }
    }
}
