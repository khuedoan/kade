use super::Host;
use crate::{Error, Result};
use kade_paths::directories::{self, Directory, LIST_LIMIT};
use kade_protocol::ProcessRef;

use kade_protocol::api::request::{ApiRequest, FilesystemRequest, TerminalRequest};
use kade_protocol::tunnel::Listener;

impl Host {
    /// List folders, and optionally regular files, on the machine that owns the shell.
    ///
    /// # Errors
    /// Reject unreadable directories and invalid or incomplete host replies.
    pub fn list_directory(&self, path: String, include_files: bool) -> Result<Directory> {
        let command = ApiRequest::Filesystem(FilesystemRequest::List {
            path,
            include_files,
        });
        let directory: Directory = self.workspace_request(&command)?.one(b'm')?;
        let files = directory.files.as_deref().unwrap_or_default();
        if directory.names.len() + files.len() > LIST_LIMIT {
            return Err(Error::ResponseLimit);
        }
        if !self.absolute_path(&directory.path)
            || directory.files.is_some() != include_files
            || [&directory.names[..], files].into_iter().any(|entries| {
                !entries.iter().all(|name| directories::valid_entry(name))
                    || !entries.windows(2).all(|pair| pair[0] < pair[1])
            })
        {
            return Err(Error::UnexpectedReply);
        }
        Ok(directory)
    }

    /// List worktrees in the repository of a running shell.
    ///
    /// # Errors
    /// Reject an unavailable shell, an oversized reply or a non-absolute path.
    pub fn worktrees(&self, process: ProcessRef) -> Result<Vec<String>> {
        let command = ApiRequest::Filesystem(FilesystemRequest::Worktrees { terminal: process });
        let paths: Vec<String> = self.workspace_request(&command)?.one(b'm')?;
        if paths.len() > LIST_LIMIT {
            return Err(Error::ResponseLimit);
        }
        if paths.iter().any(|path| !self.absolute_path(path)) {
            return Err(Error::UnexpectedReply);
        }
        Ok(paths)
    }

    /// List the TCP services started by this process and its descendants.
    ///
    /// # Errors
    /// Reject an unavailable terminal, an oversized list or an invalid process name.
    pub fn listeners(&self, process: ProcessRef) -> Result<Vec<Listener>> {
        let ports = ApiRequest::Terminal(TerminalRequest::Ports { terminal: process });
        let listeners: Vec<Listener> = self.workspace_request(&ports)?.one(b'm')?;
        if listeners.len() > Listener::LIMIT {
            return Err(Error::ResponseLimit);
        }
        if listeners.iter().any(|entry| {
            entry.process.chars().count() > Listener::NAME_LIMIT
                || entry.process.chars().any(char::is_control)
        }) {
            return Err(Error::UnexpectedReply);
        }
        Ok(listeners)
    }
}
