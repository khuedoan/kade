use super::{Error, WriteGrantKind};
use kade_paths::transfer::CopyIssue;
use std::fmt::Write as _;

/// The owner command that controls the publisher's named upload grants.
#[derive(Clone, Copy)]
pub enum UploadGrantSource {
    /// A foreground peer publisher.
    Manual,
    /// A publisher started for an invitation or desktop SSH.
    Invitation,
    /// A publisher installed as a service.
    Managed,
}

impl UploadGrantSource {
    pub(super) fn message(self, error: &Error) -> String {
        let mut message = error.to_string();
        if let Some(kind) = recommended_grant(error) {
            let (kind, option) = match kind {
                WriteGrantKind::Directory => ("dir", "--write-dir"),
                WriteGrantKind::Tree => ("tree", "--write-tree"),
                WriteGrantKind::GroupTree => ("group-tree", "--write-group-tree"),
            };
            let command = match self {
                Self::Manual => format!("kade peer serve {option} DIR"),
                Self::Invitation => format!("kade peer uploads allow {kind} DIR"),
                Self::Managed => {
                    format!("kade server install ssh://USER@HOST --label LABEL {option} DIR")
                }
            };
            write!(
                message,
                ". Ask the publisher owner to use `{command}` with the intended directory"
            )
            .expect("writing to a String");
            match self {
                Self::Invitation => message
                    .push_str(". Add `--remember` to keep this grant after the publisher restarts"),
                Self::Manual | Self::Managed => {
                    message.push_str(". Keep any other grants you still need");
                }
            }
        }
        message
    }
}

fn recommended_grant(error: &Error) -> Option<WriteGrantKind> {
    match error {
        Error::WriteGrant => Some(WriteGrantKind::Directory),
        Error::WriteTree => Some(WriteGrantKind::Tree),
        Error::Io(error) | Error::GrantUnavailable(error) | Error::DestinationExists(error)
            if CopyIssue::find(error) == Some(CopyIssue::GroupWritable) =>
        {
            Some(WriteGrantKind::GroupTree)
        }
        Error::Publish { source, .. } | Error::Commit { source, .. } => recommended_grant(source),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, UploadGrantSource};

    #[test]
    fn managed_upload_advice_uses_the_install_command() {
        let message = UploadGrantSource::Managed.message(&Error::WriteGrant);
        assert!(
            message.contains("kade server install ssh://USER@HOST --label LABEL --write-dir DIR"),
            "{message}"
        );
        assert!(message.contains("Keep any other grants"), "{message}");
    }
}
