use super::{FileView, content};
use gpui::prelude::*;
use kade_client::connection::Client;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct RemoteFile {
    pub(super) client: Arc<Client>,
    pub(super) path: Arc<str>,
    pub(super) directory: bool,
}

#[derive(Clone)]
pub(crate) enum FileDrag {
    Preview(Arc<str>, Arc<Vec<u8>>),
    Remote(RemoteFile, Option<Arc<Vec<u8>>>),
    Saved { path: Arc<Path>, directory: bool },
}
