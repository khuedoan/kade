use super::content;
use super::drag::{self, FileDrag, RemoteFile};
use kade_client::connection::Client;
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

pub(crate) enum Upload {
    Remote(RemoteFile),
    File(PathBuf),
    Image(gpui::Image),
}

enum Batch {
    Upload {
        client: Arc<Client>,
        files: Vec<Upload>,
        recursive: bool,
    },
    Download(RemoteFile),
}

struct Inserted {
    paths: Vec<String>,
    scratch: Option<TempDir>,
}

pub(crate) struct ActiveTransfer {
    names: Arc<[String]>,
    index: usize,
    percent: u8,
}
