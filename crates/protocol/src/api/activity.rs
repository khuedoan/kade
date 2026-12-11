//! Receive one activity report at a time, including empty reports.

use super::error::{Result, WorkspaceError};
use crate::api::framing::{ACTIVITY_CATALOG, CATALOG_SUBSCRIBE};
use crate::api::validation::CatalogError;
use crate::api::window::MAX_HOSTED_TERMINALS;
use crate::terminal::{Activity, TerminalNotice};
use crate::tunnel::Listener;
use crate::{BootId, ProcessRef, Rejection, SessionId, frame, terminal};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::mem;
use std::num::{NonZeroU16, NonZeroU32};

/// An activity position is independent of the structural catalog revision.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MetadataVersion {
    /// Server run that supplied this report.
    pub epoch: BootId,
    /// Strictly increasing within that run. Gaps are allowed for unchanged snapshots.
    pub revision: u64,
}

impl MetadataVersion {
    /// An earlier process sample cannot roll back a newer one or change the host.
    #[must_use]
    pub fn follows(self, previous: Self) -> bool {
        self.epoch == previous.epoch && self.revision > previous.revision
    }
}

/// A complete metadata snapshot includes a position even when the last terminal closes.
#[derive(Debug)]
pub struct MetadataSnapshot {
    /// The point in the host's activity sequence at which the terminals were read.
    pub version: MetadataVersion,
    /// The exact live or held processes on this host.
    pub terminals: Vec<TerminalMetadata>,
}

/// A job-control process group leader observed on this terminal.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ForegroundProcess {
    /// Host process ID, valid only with its start stamp.
    pub pid: NonZeroU32,
    /// Opaque OS start time that distinguishes two uses of the same PID.
    pub start: u64,
    /// Executable name without its path or command-line arguments.
    pub name: String,
}

/// A progress report from the terminal or the active program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    tag = "state",
    content = "percent",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum TerminalProgress {
    /// The task reports a percentage.
    Running(u8),
    /// The task has no known end point.
    Indeterminate,
    /// The task paused at an optional percentage.
    Paused(Option<u8>),
    /// The task failed at an optional percentage.
    Failed(Option<u8>),
}

impl TerminalProgress {
    /// The last supplied percentage, if known.
    #[must_use]
    pub const fn percent(self) -> Option<u8> {
        match self {
            Self::Running(value) => Some(value),
            Self::Indeterminate => None,
            Self::Paused(value) | Self::Failed(value) => value,
        }
    }
}

/// Display state of one terminal generation, independent of a screen attachment.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalMetadata {
    /// The boot, persistent block and live process that produced the display state.
    pub address: ProcessRef,
    /// The terminal's sanitized OSC 0 or 2 title.
    pub title: Option<String>,
    /// Display-only OSC 7 path on the reporting host. Never a launch directory.
    pub directory: Option<String>,
    /// The foreground group leader when the host can verify its terminal.
    pub foreground: Option<ForegroundProcess>,
    /// Display name from the active program report.
    pub program: Option<String>,
    /// Activity state reported by the application.
    pub status: Option<Activity>,
    /// A live progress indication, including tasks with no program report.
    pub progress: Option<TerminalProgress>,
    /// Distinct TCP ports owned by this terminal tree, in ascending order.
    pub ports: Vec<NonZeroU16>,
    /// Exit status while the host keeps the completed terminal open.
    pub exit_code: Option<u32>,
}

impl TerminalMetadata {
    fn valid(&self) -> bool {
        let clean = |name: &str| terminal::display_title(name).as_deref() == Some(name);
        self.title.as_deref().is_none_or(clean)
            && self.directory.as_deref().is_none_or(valid_directory)
            && self
                .foreground
                .as_ref()
                .is_none_or(|process| clean(&process.name) && !process.name.contains('/'))
            && self.program.as_deref().is_none_or(clean)
            && self
                .progress
                .and_then(TerminalProgress::percent)
                .is_none_or(|n| n <= 100)
            && self.ports.len() <= Listener::LIMIT
            && self.ports.windows(2).all(|pair| pair[0] < pair[1])
            && (self.exit_code.is_none()
                || (self.foreground.is_none() && self.ports.is_empty() && self.progress.is_none()))
    }
}

/// Check a decoded directory before displaying it on a host or viewer.
#[must_use]
pub fn valid_directory(path: &str) -> bool {
    path.starts_with('/') && !path.starts_with("//") && path.len() <= 4096 && !path.chars().any(|ch| {
        ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{fffd}')
    })
}

/// One active program as seen by the host. Session and tab fields carry display names.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PaneActivity {
    /// Stable catalog ID of the session.
    pub session_id: Option<SessionId>,
    /// Session of the tab. An ungrouped tab has no session.
    pub session: Option<String>,
    /// Terminal name in the host catalog.
    pub pane: String,
    /// Host run, block and process that supplied this report.
    pub address: ProcessRef,
    /// Tab that owns the pane, if any.
    pub tab: Option<String>,

    /// Pane label or a host-generated title.
    pub title: String,
    /// Program title, with the application name as fallback.
    pub program: Option<String>,
    /// Short application name for display.
    pub program_name: Option<String>,

    /// State used to rank the pane in the activity list.
    pub activity: Activity,
    /// Status text for the row, which can include progress and a message.
    pub summary: String,
}

/// A message for the original process only. Never include it in a snapshot or replay.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostNotice {
    /// Terminal name in the current catalog.
    pub pane: String,
    /// Exact host run, block and process.
    pub address: ProcessRef,
    /// OSC 9 or OSC 777 content.
    pub notice: TerminalNotice,
}

/// A complete program report or a one-time terminal event.
#[derive(Debug)]
pub enum ActivityUpdate {
    /// Replace terminal metadata without changing the activity history.
    Metadata(MetadataSnapshot),
    /// Replace the program list.
    Report(Vec<PaneActivity>),
    /// A program requested a desktop notification.
    Notice(HostNotice),
}

/// Collect a complete activity report, bounded by the host's pane limit.
#[derive(Default)]
pub struct ActivityDecoder {
    programs: Vec<PaneActivity>,
    metadata: Vec<TerminalMetadata>,
}

impl ActivityDecoder {
    /// Start a stream of pane activity reports.
    ///
    /// # Errors
    /// Returns an error if the subscription request cannot be written.
    pub fn subscribe(writer: &mut dyn Write) -> Result<Self> {
        frame::write_frame(writer, CATALOG_SUBSCRIBE, ACTIVITY_CATALOG)?;
        Ok(Self::default())
    }

    /// Return all rows at the end of a report. Heartbeats can occur between reports.
    ///
    /// # Errors
    /// Reject a host error, invalid or duplicate pane, excess row, or unexpected frame.
    pub fn receive(&mut self, op: u8, bytes: &[u8]) -> Result<Option<ActivityUpdate>> {
        match (op, bytes) {
            (b'm', _) if self.programs.is_empty() && self.metadata.len() < MAX_HOSTED_TERMINALS => {
                let row: TerminalMetadata = serde_json::from_slice(bytes)?;
                if !row.valid() {
                    return Err(CatalogError::Invalid("terminal metadata").into());
                }
                if self
                    .metadata
                    .iter()
                    .any(|r| r.address.block == row.address.block)
                {
                    return Err(CatalogError::Duplicate("terminal metadata").into());
                }
                self.metadata.push(row);
            }
            (b'z', _) if self.programs.is_empty() => {
                let version: MetadataVersion = serde_json::from_slice(bytes)?;
                if self
                    .metadata
                    .iter()
                    .any(|row| row.address.boot != version.epoch)
                {
                    return Err(CatalogError::Invalid("metadata epoch").into());
                }
                return Ok(Some(ActivityUpdate::Metadata(MetadataSnapshot {
                    version,
                    terminals: mem::take(&mut self.metadata),
                })));
            }
            (b'a', _) if self.metadata.is_empty() && self.programs.len() < MAX_HOSTED_TERMINALS => {
                let row: PaneActivity = serde_json::from_slice(bytes)?;
                if !terminal::valid_name(&row.pane) {
                    return Err(CatalogError::Invalid("activity pane").into());
                }
                if self.programs.iter().any(|r| r.pane == row.pane) {
                    return Err(CatalogError::Duplicate("activity pane").into());
                }
                self.programs.push(row);
            }
            (b'x', []) if self.metadata.is_empty() => {
                return Ok(Some(ActivityUpdate::Report(mem::take(&mut self.programs))));
            }
            (b'n', _) if self.metadata.is_empty() && self.programs.is_empty() => {
                let event: HostNotice = serde_json::from_slice(bytes)?;
                let text = &event.notice;
                let clean = TerminalNotice::from_text(
                    text.title.as_deref().unwrap_or_default(),
                    text.body.as_deref().unwrap_or_default(),
                );
                if !terminal::valid_name(&event.pane) || clean.as_ref() != Some(text) {
                    return Err(WorkspaceError::Invalid("terminal notification"));
                }
                return Ok(Some(ActivityUpdate::Notice(event)));
            }
            (b'h', []) if self.metadata.is_empty() && self.programs.is_empty() => (),
            (b'e', _) => {
                return Err(Rejection::decode(bytes)?.into());
            }
            _ => return Err(WorkspaceError::Invalid("activity update")),
        }
        Ok(None)
    }
}
