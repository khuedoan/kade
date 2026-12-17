//! Bridge one terminal stream to blocking readers and writers.

use super::{ActiveConnection, Client, OPEN_TIMEOUT, request_service};
use crate::api::{Subscription, WorkspaceReply};
use crate::terminal::{Attachment, Opening};
use crate::{Error, Result, Stream};
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::api::framing::launch;
use kade_protocol::api::request::ApiRequest;
use kade_protocol::{BootId, frame};
use kade_transport::iroh::{ReadLimit, Reader, RecvStream, SendStream, Writer};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio::time;

impl Client {
    /// Open a blocking terminal stream. The deadline applies to each read. A write failure
    /// wakes the reader.
    ///
    /// # Errors
    /// Fails if the host cannot open the stream.
    pub fn open_terminal(&self, deadline: Option<Duration>) -> Result<Stream> {
        self.open_terminal_with(&[], deadline)
    }

    /// Send the terminal request with service selection. The publisher still checks access first.
    ///
    /// # Errors
    /// Return a refusal or transport failure without retrying the request.
    pub fn open_terminal_with(&self, first: &[u8], deadline: Option<Duration>) -> Result<Stream> {
        let (read, write) = self.open_terminal_service(first, deadline)?;
        Ok(Stream::new(read, write))
    }

    /// Check the target and read the first record before the opening deadline.
    ///
    /// # Errors
    /// Return an admission failure, timeout or unexpected process without replay.
    pub(crate) fn open_attachment(
        &self,
        opening: &Opening,
        timeout: Duration,
    ) -> Result<Attachment> {
        let (pending, link) = self.handshake(opening, timeout, Opening::confirm)?;
        Ok(Attachment { link, pending })
    }

    pub(crate) fn handshake<T>(
        &self,
        opening: &Opening,
        timeout: Duration,
        accept: impl FnOnce(&Opening, &mut dyn Read) -> Result<T>,
    ) -> Result<(T, Stream)> {
        let until = time::Instant::now() + timeout;
        let active = self.workspace_connection(until)?;
        let (mut reader, writer) =
            self.open_workspace_stream(&active, until, opening.first(), None)?;
        reader.limit = Some(ReadLimit::Until(until));
        let reply = accept(opening, &mut reader)?;
        reader.limit = None;
        Ok((reply, Stream::new(reader, writer)))
    }

    fn open_terminal_service(
        &self,
        first: &[u8],
        deadline: Option<Duration>,
    ) -> Result<(Reader, impl Write + Send + 'static + use<>)> {
        let (send, recv) = self
            .device()
            .runtime()
            .block_on(self.open_pane_with(first))?;
        Ok(self.blocking_stream(send, recv, deadline))
    }

    fn blocking_stream(
        &self,
        send: SendStream,
        recv: RecvStream,
        deadline: Option<Duration>,
    ) -> (Reader, impl Write + Send + 'static + use<>) {
        let limit = deadline.map(ReadLimit::Idle);
        let (reader, writer) = self.route.blocking(send, recv, limit);
        (reader, frame::paired_writer(writer, Writer::cancel_read))
    }

    /// Subscribe and discover the workspace on one authenticated connection.
    /// Even a late reply belongs to this connection, never a replacement.
    ///
    /// # Errors
    /// Return transport failures or an invalid first snapshot.
    pub fn subscribe_catalog(
        &self,
        policy: ProtocolPolicy,
        deadline: Option<Duration>,
        canceled: impl Fn() -> bool,
    ) -> Result<Subscription> {
        let until = time::Instant::now() + OPEN_TIMEOUT;
        let active = self.workspace_connection(until)?;
        let feed = Subscription::open(policy, canceled, |request| {
            let (read, write) = self.open_workspace_stream(&active, until, request, deadline)?;
            Ok(Stream::new(read, write))
        })?;
        active.workspace.observe_catalog(&feed.first.catalog);
        Ok(feed)
    }

    /// Dispatch one command over a new terminal service stream. A command
    /// can travel with, but never bypass, service admission.
    ///
    /// # Errors
    /// Return discovery, transport, epoch or host errors without retrying an edit.
    pub fn workspace_request<'a>(
        &self,
        command: &'a ApiRequest,
        expected: Option<BootId>,
        deadline: Option<Duration>,
        policy: ProtocolPolicy,
    ) -> Result<WorkspaceReply<'a>> {
        let until = time::Instant::now() + OPEN_TIMEOUT;
        self.request_with_limit(
            command,
            expected,
            until,
            || deadline.map(ReadLimit::Idle),
            policy,
        )
    }

    pub(crate) fn workspace_request_before<'a>(
        &self,
        command: &'a ApiRequest,
        expected: BootId,
        until: time::Instant,
    ) -> Result<WorkspaceReply<'a>> {
        self.request_with_limit(
            command,
            Some(expected),
            until,
            || Some(ReadLimit::Until(until)),
            ProtocolPolicy::Exact,
        )
    }

    fn request_with_limit<'a>(
        &self,
        command: &'a ApiRequest,
        expected: Option<BootId>,
        until: time::Instant,
        limit: impl Fn() -> Option<ReadLimit>,
        policy: ProtocolPolicy,
    ) -> Result<WorkspaceReply<'a>> {
        let active = self.workspace_connection(until)?;
        let (read, write, host) = active.workspace.request(
            |first| {
                let (mut read, write) = self.open_workspace_stream(&active, until, first, None)?;
                read.limit = limit();
                Ok((read, write))
            },
            command,
            expected,
            policy,
        )?;
        Ok(WorkspaceReply {
            link: Stream::new(read, write),
            command,
            host,
        })
    }

    /// Open an identified terminal without a second attachment stream. The
    /// initial deadline covers admission and the receipt, not the live terminal.
    ///
    /// # Errors
    /// Return an uncertain or refused launch without trying a second create.
    pub fn open_launch(&self, request: &launch::Request) -> Result<(launch::Receipt, Stream)> {
        let until = time::Instant::now() + OPEN_TIMEOUT;
        let active = self.workspace_connection(until)?;
        let (receipt, mut reader, writer) = active.workspace.launch(request, |first| {
            let (mut reader, writer) = self.open_workspace_stream(&active, until, first, None)?;
            reader.limit = Some(ReadLimit::Until(until));
            Ok((reader, writer))
        })?;
        reader.limit = None;
        Ok((receipt, Stream::new(reader, writer)))
    }

    fn workspace_connection(&self, until: time::Instant) -> Result<Arc<ActiveConnection>> {
        self.device().runtime().block_on(async {
            time::timeout_at(until, self.active_connection())
                .await
                .map_err(|source| {
                    Error::Timeout("Timed out connecting to an Iroh workspace", source)
                })?
        })
    }

    fn open_workspace_stream(
        &self,
        active: &ActiveConnection,
        until: time::Instant,
        first: &[u8],
        deadline: Option<Duration>,
    ) -> Result<(Reader, impl Write + Send + 'static + use<>)> {
        let request = super::terminal_request(first);
        let (send, recv) = self.device().runtime().block_on(async {
            const TIMEOUT: &str = "Timed out opening an Iroh workspace stream";
            let streams = time::timeout_at(until, active.link.open_stream())
                .await
                .map_err(|source| Error::Timeout(TIMEOUT, source))??;
            let admission = time::timeout_at(until, request_service(streams, &request))
                .await
                .map_err(|source| Error::Timeout(TIMEOUT, source))
                .and_then(|result| result.map_err(Into::into));
            let admitted = if first.first() == Some(&launch::LAUNCH_ATTACH) {
                admission.map_err(Error::unconfirmed)?
            } else {
                admission?
            };
            Ok::<_, Error>(admitted.into_stream()?)
        })?;
        Ok(self.blocking_stream(send, recv, deadline))
    }
}
