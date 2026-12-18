use crate::persistence;
use std::path::{PathBuf, StripPrefixError};
use std::time::SystemTimeError;
use std::{io, result};
use thiserror::Error;

/// A program could not be identified or restarted.
#[derive(Debug, Error, strum::AsRefStr)]
pub enum Error {
    /// A file or terminal operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A state directory could not be resolved.
    #[error(transparent)]
    Location(#[from] kade_paths::Error),
    /// A saved record could not be encoded or decoded.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The system clock precedes the Unix epoch.
    #[error(transparent)]
    Time(#[from] SystemTimeError),
    /// A saved working directory is not UTF-8.
    #[error("Invalid working directory")]
    Directory,
    /// The workspace store could not update the restart command.
    #[error(transparent)]
    Store(#[from] persistence::Error),
    /// The restart target is relative.
    #[error("Expected an absolute {0} path")]
    Absolute(&'static str),
    /// The transcript path does not refer to a regular file.
    #[error("Expected a transcript file")]
    Transcript,
    /// The directory cannot be identified after a restart.
    #[error("Cannot verify restart directory creation time")]
    Created(#[source] io::Error),
    /// An executable path cannot be resolved.
    #[error("Read executable {0}")]
    Canonicalize(PathBuf, #[source] io::Error),
    /// The named file cannot be executed.
    #[error("Expected an executable at {0}")]
    Executable(PathBuf),
    /// The saved executable is missing or has changed.
    #[error("Cannot verify the saved executable")]
    ExecutableChanged,
    /// The saved directory is missing or has changed.
    #[error("Cannot verify the saved directory")]
    DirectoryChanged,
    /// The shell could not prepare the resume command.
    #[error("Cannot prepare the shell for a restart")]
    ShellStartup,
    /// The rules file cannot be opened.
    #[error("Open {0}")]
    RulesFile(PathBuf, #[source] io::Error),
    /// The rules file type, owner or mode is invalid.
    #[error("Restart rules must be in a file owned by this user and writable only by its owner")]
    RulesOwner,
    /// The rules file exceeds its byte limit.
    #[error("Restart rule file is too large")]
    RulesLimit,
    /// The rule has no restart command.
    #[error("A resume command is required")]
    ResumeCommand,
    /// A rule includes an argument with a NUL byte.
    #[error("Invalid resume argument")]
    Argument,
    /// More than one rule matches a program.
    #[error("A program appears in more than one restart rule")]
    DuplicateRule,
    /// A program session ID is malformed.
    #[error("Invalid session ID")]
    AgentId(#[from] uuid::Error),
    /// The session directory requires an absolute project path.
    #[error("Expected an absolute Pi project path")]
    ProjectRoot(#[from] StripPrefixError),
    /// The project name cannot be represented in UTF-8.
    #[error("Invalid Pi project")]
    ProjectName,
    /// Two files match the same session.
    #[error("Ambiguous Pi session")]
    AmbiguousSession,
    /// No transcript matches the session.
    #[error("Missing Pi session")]
    MissingSession,
    /// The reported path differs from the current session path.
    #[error("The saved transcript changed")]
    TranscriptChanged,
    /// The agent did not supply its transcript.
    #[error("Missing Claude transcript")]
    MissingTranscript,
    /// The program arguments do not identify one resumable session.
    #[error("Unsupported agent command")]
    AgentOptions,
    /// The encoded report exceeds the terminal message limit.
    #[error("Restart report is too large")]
    ReportLimit,
}

pub(crate) type Result<T> = result::Result<T, Error>;
