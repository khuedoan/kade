use super::Startup;
use super::ssh::Reason;
use crate::api::print_api;
use anyhow::Result;
use kade_release::Channel;
use serde::Serialize;
use std::{error, fmt};

#[derive(Clone, Copy)]
pub(super) enum Output {
    Human,
    Json,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Target {
    Local,
    Ssh,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Manager {
    Systemd,
    #[cfg(target_os = "macos")]
    Launchd,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Method {
    Local,
    Existing,
    Upload,
    Replace,
    Channel,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Validate,
    ReadExecutable,
    InspectRelease,
    VerifyRelease,
    UploadExecutable,
    InstallStartup,
    EnablePublisher,
    SaveHost,
}

impl Stage {
    const fn failure_diagnostic(self, target: &Target) -> &'static str {
        match (self, target) {
            (Self::Validate, _) => "Check the server install options and device policy",
            (Self::ReadExecutable, _) => {
                "Cannot read the local Kade executable. Check --binary and --replace-binary"
            }
            (Self::InspectRelease, _) => "Could not inspect the SSH host for a signed release",
            (Self::VerifyRelease, _) => "Could not verify or download the signed release",
            (Self::UploadExecutable, _) => "Could not upload and verify the executable over SSH",
            (Self::InstallStartup, Target::Ssh) => {
                "SSH service setup failed. Check SSH access and the remote user service"
            }
            (Self::InstallStartup, Target::Local) => {
                "Could not enable local server startup. Check the service manager for this account"
            }
            (Self::EnablePublisher, _) => {
                "The workspace service is installed. Could not enable the workspace publisher"
            }
            (Self::SaveHost, _) => {
                "The workspace service is installed. Could not pair with or save the SSH host"
            }
        }
    }
}

#[derive(Debug)]
pub(super) enum LocalError {
    WorkspaceSelector,
    WriteDirectoryLabel,
    InvalidExecutable,
    InvalidFeed,
    MissingFeed,
}

impl fmt::Display for LocalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::WorkspaceSelector => "Select the local workspace. Use --server local",
            Self::WriteDirectoryLabel => "Use --label with --write-dir or --clear-write-dirs",
            Self::InvalidExecutable => "Expected a 64-bit Linux ELF executable for x86-64 or ARM64",
            Self::InvalidFeed => "This package has an invalid signed release feed configuration",
            Self::MissingFeed => {
                "This package has no signed release feed. Use --binary FILE or an already installed Kade executable."
            }
        })
    }
}

impl error::Error for LocalError {}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Warning {
    #[cfg(target_os = "linux")]
    AccountLingeringUnavailable,
    RemoteAccountLingeringUnverified,
}

#[derive(Debug)]
pub(super) enum ConfirmationError {
    Required,
    Declined,
}

impl fmt::Display for ConfirmationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Required => "Use --yes to confirm SSH service setup",
            Self::Declined => "Canceled",
        })
    }
}

impl error::Error for ConfirmationError {}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Code {
    ConfirmationRequired,
    Canceled,
    ValidationFailed,
    OperationFailed,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
enum Outcome {
    Installed,
    Refused {
        stage: Stage,
        code: Code,
    },
    Failed {
        stage: Stage,
        code: Code,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<Reason>,
    },
}

#[derive(Serialize)]
pub(super) struct Request {
    pub(super) target: Target,
    pub(super) manager: Manager,
    pub(super) method: Method,
    pub(super) startup_requested: Startup,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) channel: Option<Channel>,
}

#[derive(Serialize)]
pub(super) struct Progress {
    #[serde(skip)]
    output: Output,
    #[serde(skip)]
    current: Stage,
    completed: Vec<Stage>,
    warnings: Vec<Warning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_label: Option<String>,
}

#[derive(Serialize)]
struct Report {
    #[serde(flatten)]
    request: Request,
    #[serde(flatten)]
    progress: Progress,
    #[serde(flatten)]
    outcome: Outcome,
}

impl Progress {
    pub(super) const fn new(output: Output) -> Self {
        Self {
            output,
            current: Stage::Validate,
            completed: Vec::new(),
            warnings: Vec::new(),
            saved_label: None,
        }
    }

    pub(super) fn step<T>(
        &mut self,
        stage: Stage,
        action: impl FnOnce(Output) -> Result<T>,
    ) -> Result<T> {
        self.current = stage;
        let result = action(self.output)?;
        self.current = Stage::Validate;
        self.completed.push(stage);
        Ok(result)
    }

    pub(super) const fn output(&self) -> Output {
        self.output
    }

    pub(super) fn warn(&mut self, warning: Warning) {
        self.warnings.push(warning);
    }

    pub(super) fn save_label(&mut self, label: String) {
        self.saved_label = Some(label);
    }

    pub(super) fn finish(self, request: Request, result: Result<()>) -> Result<()> {
        if matches!(self.output, Output::Human) {
            return result;
        }

        let stage = self.current;
        let fallback = stage.failure_diagnostic(&request.target);
        let outcome = match &result {
            Ok(()) => Outcome::Installed,
            Err(error) => match error.downcast_ref::<ConfirmationError>() {
                Some(ConfirmationError::Required) => Outcome::Refused {
                    stage,
                    code: Code::ConfirmationRequired,
                },
                Some(ConfirmationError::Declined) => Outcome::Refused {
                    stage,
                    code: Code::Canceled,
                },
                None if matches!(stage, Stage::Validate | Stage::ReadExecutable) => {
                    Outcome::Refused {
                        stage,
                        code: Code::ValidationFailed,
                    }
                }
                None => Outcome::Failed {
                    stage,
                    code: Code::OperationFailed,
                    reason: error.downcast_ref::<Reason>().copied(),
                },
            },
        };
        print_api(&Report {
            request,
            progress: self,
            outcome,
        })?;
        result.map_err(|error| {
            if let Some(confirmation) = error.downcast_ref::<ConfirmationError>() {
                return anyhow::Error::msg(confirmation.to_string());
            }
            if let Some(local) = error.downcast_ref::<LocalError>() {
                return anyhow::Error::msg(local.to_string());
            }
            if let Some(reason) = error.downcast_ref::<Reason>() {
                return anyhow::Error::msg(reason.to_string());
            }
            anyhow::Error::msg(fallback)
        })
    }
}
