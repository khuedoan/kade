use super::signed::SignedInstall;
use super::{Options, Startup, WriteDirectoryOptions, systemd};
use anyhow::Result;
use kade_release::Digest;
use std::ffi::OsString;

#[derive(clap::Subcommand, PartialEq, Eq)]
pub(crate) enum InstallStage {
    Replace {
        previous: Digest,
        #[arg(long)]
        user: bool,
    },
    Signed {
        expected: SignedInstall,
        #[arg(long)]
        user: bool,
    },
    Publisher {
        #[command(flatten)]
        grants: WriteDirectoryOptions,
    },
}

impl InstallStage {
    pub(in crate::cli::server) fn run(self) -> Result<()> {
        Options::check_workspace()?;
        match self {
            Self::Replace { previous, user } => systemd::apply_upload(
                Startup::new(user),
                systemd::ManagedUpload::Replace(previous),
            ),
            Self::Signed { expected, user } => {
                systemd::apply_upload(Startup::new(user), systemd::ManagedUpload::Signed(expected))
            }
            Self::Publisher { grants } => systemd::enable_publisher(grants.into_directories()),
        }
    }
}

pub(crate) fn translate_legacy_install_args(args: &mut Vec<OsString>) {
    let [_, server, install, tail @ ..] = args.as_slice() else {
        return;
    };
    if server != "server" || install != "install" {
        return;
    }

    let (user, tail) = match tail {
        [user, tail @ ..] if user == "--user" => (true, tail),
        tail => (false, tail),
    };
    let mut stage = match tail {
        [flag, previous] if flag == "--replace-upload" => {
            vec!["replace".into(), previous.clone()]
        }
        [flag, expected] if flag == "--install-signed-upload" => {
            vec!["signed".into(), expected.clone()]
        }
        [flag, grants @ ..] if flag == "--enable-workspace-publisher" && !user => {
            let mut stage = vec!["publisher".into()];
            stage.extend_from_slice(grants);
            stage
        }
        _ => return,
    };
    if user {
        stage.push("--user".into());
    }

    args.truncate(2);
    args.push("install-stage".into());
    args.append(&mut stage);
}
