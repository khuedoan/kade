//! Send a complete workspace once, then refer to unchanged rows of the previous revision.

use crate::api::block::{MAX_SERVICES, ServiceView, TerminalResource};
use crate::api::catalog::{CatalogVersion, FocusRequest, WorkspaceSnapshot};
use crate::api::discovery::{ProtocolPolicy, decode_with};
use crate::api::error::{Result, WorkspaceError};
use crate::api::framing::{CATALOG_SUBSCRIBE, WORKSPACE_CATALOG};
use crate::api::session::{MAX_HOSTED_SESSIONS, SessionView};
use crate::api::validation::CatalogError;
use crate::api::window::{
    FileWindow, MAX_HOSTED_TERMINALS, MAX_HOSTED_WINDOWS, SplitPolicy, WindowView,
};
use crate::{Rejection, frame};
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Row<T> {
    Previous(usize),
    Changed(T),
}

fn changes<'a, T: Eq>(before: &[T], after: &'a [T]) -> Option<Vec<Row<&'a T>>> {
    (before != after).then(|| {
        after
            .iter()
            .map(|row| {
                before
                    .iter()
                    .position(|old| old == row)
                    .map_or(Row::Changed(row), Row::Previous)
            })
            .collect()
    })
}

fn apply<T>(collection: &mut Vec<T>, rows: Option<Vec<Row<T>>>, limit: usize) -> Result<()> {
    let Some(rows) = rows else { return Ok(()) };
    if rows.len() > limit {
        return Err(CatalogError::Limit.into());
    }
    let mut previous: Vec<_> = collection.drain(..).map(Some).collect();
    for row in rows {
        collection.push(match row {
            Row::Changed(value) => value,
            Row::Previous(index) => previous
                .get_mut(index)
                .and_then(Option::take)
                .ok_or(CatalogError::Invalid("catalog row index"))?,
        });
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta<Term, Service, Session, Window> {
    base: CatalogVersion,
    revision: u64,
    focus: Option<FocusRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    split_policy: Option<SplitPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    undo_seconds: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terminals: Option<Vec<Row<Term>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions: Option<Vec<Row<Session>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    services: Option<Vec<Row<Service>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    windows: Option<Vec<Row<Window>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_windows: Option<Vec<FileWindow>>,
}

impl WorkspaceSnapshot {
    /// Write the first snapshot or a delta against the last snapshot sent on this connection.
    ///
    /// # Errors
    /// Reject a different host run, unordered revisions, oversized updates or a failed write.
    pub fn write_after(&self, stream: &mut dyn Write, previous: Option<&Self>) -> Result<()> {
        let Some(previous) = previous else {
            return Ok(frame::write_message(
                stream,
                b'm',
                &serde_json::to_vec(self)?,
            )?);
        };
        let old = &previous.catalog;
        let new = &self.catalog;
        if new.version.epoch != old.version.epoch || new.version.revision <= old.version.revision {
            return Err(WorkspaceError::Order);
        }
        let delta = Delta {
            base: old.version,
            revision: new.version.revision,
            focus: new.focus.clone(),
            split_policy: (old.split_policy != new.split_policy).then_some(new.split_policy),
            undo_seconds: (old.undo_seconds != new.undo_seconds).then_some(new.undo_seconds),
            terminals: changes(&old.terminals, &new.terminals),
            services: changes(&old.services, &new.services),
            sessions: changes(&old.sessions, &new.sessions),
            file_windows: (old.file_windows != new.file_windows).then(|| new.file_windows.clone()),
            windows: changes(&previous.windows, &self.windows),
        };
        Ok(frame::write_message(
            stream,
            b'd',
            &serde_json::to_vec(&delta)?,
        )?)
    }

    fn updated(&self, bytes: &[u8]) -> Result<Self> {
        let delta: Delta<TerminalResource, ServiceView, SessionView, WindowView> =
            serde_json::from_slice(bytes)?;
        if delta.base != self.catalog.version || delta.revision <= delta.base.revision {
            return Err(WorkspaceError::Order);
        }
        let mut next = self.clone();
        next.catalog.version.revision = delta.revision;
        next.catalog.focus = delta.focus;
        if let Some(files) = delta.file_windows {
            next.catalog.file_windows = files;
        }
        if let Some(policy) = delta.split_policy {
            next.catalog.split_policy = policy;
        }
        if let Some(seconds) = delta.undo_seconds {
            next.catalog.undo_seconds = seconds;
        }
        apply(&mut next.catalog.services, delta.services, MAX_SERVICES)?;
        apply(
            &mut next.catalog.terminals,
            delta.terminals,
            MAX_HOSTED_TERMINALS,
        )?;
        apply(
            &mut next.catalog.sessions,
            delta.sessions,
            MAX_HOSTED_SESSIONS,
        )?;
        apply(&mut next.windows, delta.windows, MAX_HOSTED_WINDOWS)?;
        Ok(next)
    }
}

/// Validate one ordered catalog subscription. Reconnecting requires a new decoder.
#[derive(Default)]
pub struct CatalogDecoder {
    last: Option<WorkspaceSnapshot>,
    partial: Option<Vec<u8>>,
    policy: ProtocolPolicy,
}

impl CatalogDecoder {
    /// Subscribe to this host's workspace.
    ///
    /// # Errors
    /// Returns an error if the request cannot be written.
    pub fn subscribe(writer: &mut dyn Write) -> Result<Self> {
        Self::subscribe_with(writer, ProtocolPolicy::Exact)
    }

    /// Subscribe with an explicit catalog version policy.
    ///
    /// # Errors
    /// Return an error if the request cannot be written.
    pub fn subscribe_with(writer: &mut dyn Write, policy: ProtocolPolicy) -> Result<Self> {
        frame::write_frame(writer, CATALOG_SUBSCRIBE, WORKSPACE_CATALOG)?;
        Ok(Self {
            policy,
            ..Self::default()
        })
    }

    /// Return a complete snapshot after checking the update against the last accepted revision.
    ///
    /// # Errors
    /// Reject an invalid frame, wrong base revision, incompatible protocol or invalid layout.
    pub fn receive(&mut self, op: u8, bytes: &[u8]) -> Result<Option<WorkspaceSnapshot>> {
        let data;
        let bytes = if let Some(mut partial) = self.partial.take() {
            if !frame::append_message(&mut partial, op, bytes)? {
                self.partial = Some(partial);
                return Ok(None);
            }
            data = partial;
            data.as_slice()
        } else {
            match op {
                b'h' if bytes.is_empty() => return Ok(None),
                b'e' => {
                    return Err(Rejection::decode(bytes)?.into());
                }
                b'm' if self.last.is_none() => (),
                b'd' if self.last.is_some() => (),
                _ => return Err(WorkspaceError::Invalid("workspace catalog frame")),
            }
            if bytes.is_empty() {
                self.partial = Some(Vec::new());
                return Ok(None);
            }
            bytes
        };

        let snapshot = match &self.last {
            None => decode_with(bytes, self.policy)?.1,
            Some(previous) => previous.updated(bytes)?,
        };
        snapshot.validate()?;
        self.last = Some(snapshot.clone());
        Ok(Some(snapshot))
    }
}
