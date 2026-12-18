use anyhow::Result;
use clap::{Subcommand, ValueEnum};
use kade_server::publisher::{WriteGrantKind, bootstrap};
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Kind {
    /// Allow a named file or a direct child directory.
    Dir,
    /// Allow existing directories at any depth.
    Tree,
    /// Also allow writes by one of this account's groups on owned entries.
    GroupTree,
}

impl Kind {
    const fn grant_kind(self) -> WriteGrantKind {
        match self {
            Self::Dir => WriteGrantKind::Directory,
            Self::Tree => WriteGrantKind::Tree,
            Self::GroupTree => WriteGrantKind::GroupTree,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum Uploads {
    /// Allow named uploads to an owned directory. Use an absolute path.
    Allow {
        #[arg(value_enum)]
        kind: Kind,
        #[arg(value_name = "DIR")]
        directory: PathBuf,
        /// Keep the grant when the invitation publisher restarts.
        #[arg(long)]
        remember: bool,
    },
    /// List the running publisher's grants.
    List {
        /// List saved grants even if the invitation publisher is stopped.
        #[arg(long)]
        remembered: bool,
    },
    /// Withdraw a grant, including any saved grant for the directory.
    Withdraw {
        #[arg(value_name = "DIR")]
        directory: PathBuf,
    },
}

impl Uploads {
    pub(super) fn run(self) -> Result<()> {
        use bootstrap::UploadRequest;

        let list = matches!(self, Self::List { .. });
        let request = match self {
            Self::Allow {
                kind,
                directory,
                remember,
            } => {
                let grant = kind.grant_kind().at(directory);
                Some(if remember {
                    UploadRequest::Remember(grant)
                } else {
                    UploadRequest::Allow(grant)
                })
            }
            Self::List { remembered: false } => Some(UploadRequest::List),
            Self::List { remembered: true } => None,
            Self::Withdraw { directory } => Some(UploadRequest::Withdraw(directory)),
        };
        let mut grants = match request.as_ref() {
            Some(request) => bootstrap::uploads(kade_paths::workspace_dir().as_deref(), request)?,
            None => bootstrap::remembered_uploads()?,
        };
        if list {
            grants.sort_unstable_by(|left, right| left.path().cmp(right.path()));
            for grant in grants {
                let name = Kind::value_variants()
                    .iter()
                    .find(|kind| kind.grant_kind() == grant.kind())
                    .and_then(ValueEnum::to_possible_value)
                    .expect("each upload grant kind has a CLI value");
                println!("{}\t{}", name.get_name(), grant.path().display());
            }
        }
        Ok(())
    }
}
