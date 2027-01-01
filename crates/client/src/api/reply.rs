//! Read the records of one reply.

use super::{Reply, RequestHost, Response, read_reply, response, stream_ready};
use crate::{Error, Result, Stream};
use kade_protocol::api::discovery::WorkspaceProtocol;

use kade_protocol::api::block::BlockStream;
use kade_protocol::api::catalog::{CatalogVersion, CloseReceipt, PlacementReceipt};
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, FilesystemRequest, ServerRequest, SessionRequest, WindowRequest,
};
use kade_protocol::api::session::{InitialWindowReceipt, SessionCreateReceipt, SessionView};
use kade_protocol::api::window::{MAX_HOSTED_WINDOWS, WindowBuildReceipt, WindowView};
use kade_protocol::{BlockId, BootId, WindowId};
use serde::de::{DeserializeOwned, IgnoredAny};
use std::collections::BTreeSet;

/// The result of creating a session on a compatible host.
#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
pub enum SessionCreation {
    /// A current host confirms the commit and the initial windows.
    Committed(SessionCreateReceipt),
    /// Older hosts can only return the empty session's ID and name.
    Legacy(SessionView),
}

/// A request owns its link until the final frame confirms the entire reply.
pub struct WorkspaceReply<'request> {
    pub(crate) link: Stream,
    pub(crate) command: &'request ApiRequest,
    pub(crate) host: RequestHost,
}

fn check_initial_window(
    id: Option<WindowId>,
    pane_count: usize,
    actual: &InitialWindowReceipt,
    epoch: BootId,
    blocks: &mut BTreeSet<BlockId>,
) -> Result<()> {
    if id.is_some_and(|id| id != actual.window)
        || actual.terminals().count() != pane_count
        || !actual
            .terminals()
            .all(|terminal| terminal.process.boot == epoch && blocks.insert(terminal.process.block))
    {
        return Err(Error::ReceiptTarget("initial window"));
    }
    Ok(())
}

impl WorkspaceReply<'_> {
    /// Read the next frame using the request that opened this stream.
    ///
    /// # Errors
    /// Return a host error or reject an invalid or incomplete frame.
    pub fn read_next(&mut self) -> Result<Reply> {
        read_reply(&mut *self.link.read, self.command)
    }

    /// Collect a bounded reply, including the command exit status.
    ///
    /// # Errors
    /// Reject a host error, timeout, invalid record or oversized response.
    pub fn read_all(mut self) -> Result<Response> {
        response(&mut *self.link.read, self.command)
    }

    /// Take the connection after a tunnel or event subscription is accepted.
    ///
    /// # Errors
    /// Reject a different operation, a refusal or a missing acknowledgement.
    pub fn into_stream(mut self) -> Result<Stream> {
        match self.command {
            ApiRequest::Server(ServerRequest::Events { .. })
            | ApiRequest::Filesystem(FilesystemRequest::Watch)
            | ApiRequest::Block(BlockRequest::Stream {
                request: BlockStream::Connect | BlockStream::Accept,
                ..
            }) => {
                stream_ready(&mut *self.link.read)?;
                Ok(self.link)
            }
            _ => Err(Error::UnexpectedReply),
        }
    }

    /// Read one record of the requested type. An empty final frame ends the list.
    ///
    /// # Errors
    /// Reject a wrong tag, a malformed record, a host error or an incomplete reply.
    pub fn row<T: DeserializeOwned>(&mut self, tag: u8) -> Result<Option<T>> {
        match self.read_next()? {
            Reply::Record(op, data) if op == tag => Ok(Some(serde_json::from_slice(&data)?)),
            Reply::Finished(None) => Ok(None),
            _ => Err(Error::UnexpectedReply),
        }
    }

    /// Require a single record followed by a successful end of reply.
    ///
    /// # Errors
    /// Return a read error or reject a missing or duplicate record.
    pub fn one<T: DeserializeOwned>(mut self, tag: u8) -> Result<T> {
        self.read_one(tag)
    }

    fn read_one<T: DeserializeOwned>(&mut self, tag: u8) -> Result<T> {
        let value = self.row(tag)?.ok_or(Error::RecordCount)?;
        if self.row::<IgnoredAny>(tag)?.is_some() {
            return Err(Error::RecordCount);
        }

        Ok(value)
    }

    /// Confirm a versioned change on the run that accepted the request.
    ///
    /// # Errors
    /// Reject a missing, duplicate or stale receipt.
    pub fn version(mut self) -> Result<CatalogVersion> {
        let version: CatalogVersion = self.read_one(b't')?;
        self.check_run(&version)?;
        Ok(version)
    }

    fn check_run(&self, version: &CatalogVersion) -> Result<()> {
        if self.host.epoch != version.epoch {
            return Err(Error::ReceiptRun);
        }
        Ok(())
    }

    /// Decode the creation result using the protocol agreed on this stream.
    ///
    /// # Errors
    /// Reject a mismatched session or a reply in the wrong format.
    pub fn session_creation(mut self) -> Result<SessionCreation> {
        if matches!(
            self.host.protocol,
            WorkspaceProtocol::Current | WorkspaceProtocol::V27
        ) {
            return self.created_session().map(SessionCreation::Committed);
        }
        let ApiRequest::Session(SessionRequest::Create {
            id,
            name,
            initial_windows,
        }) = self.command
        else {
            return Err(Error::UnexpectedReply);
        };
        let session: SessionView = self.read_one(b't')?;
        if !initial_windows.is_empty()
            || session.id != *id
            || !SessionView::valid_name(&session.name)
            || name.as_ref().is_some_and(|name| *name != session.name)
        {
            return Err(Error::ReceiptTarget("session"));
        }
        Ok(SessionCreation::Legacy(session))
    }

    /// Confirm creation of a session and any initial windows.
    ///
    /// # Errors
    /// Reject an incomplete, mismatched, or stale creation receipt.
    pub fn created_session(mut self) -> Result<SessionCreateReceipt> {
        let ApiRequest::Session(SessionRequest::Create {
            id,
            name,
            initial_windows,
        }) = self.command
        else {
            return Err(Error::UnexpectedReply);
        };
        let receipt: SessionCreateReceipt = self.read_one(b't')?;
        self.check_run(&receipt.version)?;
        if receipt.id != *id
            || !SessionView::valid_name(&receipt.name)
            || name.as_ref().is_some_and(|name| *name != receipt.name)
            || receipt.initial_windows.len() != initial_windows.len()
        {
            return Err(Error::ReceiptTarget("session"));
        }

        let mut windows = BTreeSet::new();
        let mut blocks = BTreeSet::new();
        for (expected, actual) in initial_windows.iter().zip(&receipt.initial_windows) {
            if !windows.insert(actual.window) {
                return Err(Error::ReceiptTarget("initial window"));
            }
            check_initial_window(
                expected.id(),
                expected.pane_count(),
                actual,
                self.host.epoch,
                &mut blocks,
            )?;
        }
        Ok(receipt)
    }

    /// Confirm the scope, version and terminal identities of a window build.
    ///
    /// # Errors
    /// Reject an incomplete, mismatched, or stale build receipt.
    pub fn built_window(mut self) -> Result<WindowBuildReceipt> {
        let mut blocks = BTreeSet::new();
        let (id, pane_count, scope, first_name) = match self.command {
            ApiRequest::Window(WindowRequest::Build {
                session, window, ..
            }) => (window.id(), window.pane_count(), Some(*session), None),
            ApiRequest::Window(WindowRequest::Split { target, layout, .. }) => {
                blocks.extend(target.anchor.members().map(|anchor| anchor.block));
                (
                    Some(target.id),
                    layout.pane_count(),
                    None,
                    Some(target.pane.as_str()),
                )
            }
            _ => return Err(Error::UnexpectedReply),
        };
        let receipt: WindowBuildReceipt = self.read_one(b't')?;
        self.check_run(&receipt.version)?;
        if scope.is_some_and(|expected| expected != receipt.session) {
            return Err(Error::ReceiptTarget("window scope"));
        }
        if first_name.is_some_and(|expected| expected != receipt.window.terminal.name) {
            return Err(Error::ReceiptTarget("split terminal"));
        }
        check_initial_window(
            id,
            pane_count,
            &receipt.window,
            self.host.epoch,
            &mut blocks,
        )?;
        Ok(receipt)
    }

    /// Confirm the exact close requested on this host run.
    ///
    /// # Errors
    /// Reject an invalid confirmation or a request that does not close a selection.
    pub fn closed(mut self) -> Result<CloseReceipt> {
        let (ApiRequest::Session(SessionRequest::Close { close, at, .. })
        | ApiRequest::Window(
            WindowRequest::Close { close, at, .. } | WindowRequest::CloseBlocks { close, at, .. },
        )) = self.command
        else {
            return Err(Error::UnexpectedReply);
        };
        let receipt: CloseReceipt = self.read_one(b't')?;
        self.check_run(&receipt.version)?;
        if receipt.close != *close
            || !receipt.version.observes(at)
            || receipt.version.revision == at.revision
        {
            return Err(Error::ReceiptTarget("close"));
        }
        Ok(receipt)
    }

    /// Check which process moved and where the host placed it.
    ///
    /// # Errors
    /// Reject a different process, destination, split or server run.
    pub fn moved(mut self) -> Result<CatalogVersion> {
        let receipt: PlacementReceipt = self.read_one(b't')?;
        receipt.validate()?;
        self.check_run(&receipt.version)?;
        let ApiRequest::Block(BlockRequest::Move { pane, to, .. }) = self.command else {
            return Err(Error::UnexpectedReply);
        };
        if *pane != receipt.terminal.process || !to.matches(&receipt.destination, pane.block) {
            return Err(Error::ReceiptTarget("pane move"));
        }
        Ok(receipt.version)
    }

    /// Read a bounded tab list and verify the tab IDs and pane owners.
    ///
    /// # Errors
    /// Reject malformed records, duplicate owners, or a list above the host limit.
    pub fn tabs(self) -> Result<Vec<WindowView>> {
        let tabs = self.rows::<WindowView>(b't', MAX_HOSTED_WINDOWS)?;
        WindowView::validate_set(&tabs)?;
        Ok(tabs)
    }

    /// Collect the entire reply before exposing any records.
    ///
    /// # Errors
    /// Reject a read error or more than `limit` records.
    pub fn rows<T: DeserializeOwned>(mut self, tag: u8, limit: usize) -> Result<Vec<T>> {
        let mut rows = Vec::new();
        while let Some(row) = self.row(tag)? {
            if rows.len() >= limit {
                return Err(Error::ResponseLimit);
            }
            rows.push(row);
        }

        Ok(rows)
    }
}
