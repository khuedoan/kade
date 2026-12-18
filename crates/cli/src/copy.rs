//! Resolve machine labels once before opening a batch of transfers.

mod route;

pub(crate) use self::route::Selection;
use self::route::{Origin, Plan, Route};
use crate::cli::Selector;
use anyhow::{Context as _, Result, ensure};
use clap::Args;
use clap::builder::{BoolishValueParser, TypedValueParser as _};
use kade_client::connection::{Client, ClientPool};
use kade_client::files::{
    CopyAttributes, CopyEvent, CopyLinks, CopyOptions, CopyPermissions, FileCopyMode, FileError,
    LocalTargets, MAX_BATCH_ITEMS, RemoteTarget, SelectedPaths, SelectionMode, SelectionSyntax,
    Transfer, TreeCopyMode,
};
use kade_paths::transfer::merge::BatchReceiver;
use kade_paths::transfer::{CopyIssue, display_control, resolve_copy_parent};
use kade_protocol::BlockId;
use kade_protocol::filesystem::{CopyKey, CopyLayout, CopyName};
use sha2::{Digest as _, Sha256};
use std::borrow::Cow;
use std::cell::Cell;
use std::path::{self, Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;
use std::{env, io};

/// Copy files or directories through authorized hosts.
///
/// Use `HOST:/absolute/path` or `HOST:path` relative to the host account's home.
/// Quote a remote wildcard pattern. An existing bracketed name such as `[id].tsx`
/// takes precedence. Use `--wildcard` to expand brackets even when the name exists.
/// Use `HOST:` for a private upload.
/// HOST is a saved label or public key. Use a leading colon for the host
/// selected by `--server` or `KADE_SERVER`. With no selection, Kade reads the address from stdin.
#[derive(Args)]
pub(super) struct Copy {
    /// Print progress on standard error.
    #[arg(long)]
    progress: bool,
    #[command(flatten)]
    files: Files,
}

#[derive(Args)]
pub(crate) struct Files {
    /// Include directories and their contents.
    #[arg(short, long)]
    pub(crate) recursive: bool,
    #[command(flatten)]
    pub(crate) write: WriteFlags,
    #[command(flatten)]
    pub(crate) paths: PathOptions,
    #[command(flatten)]
    pub(crate) source_flags: SourceFlags,
    /// Use the exact destination path, even if a directory already exists there.
    #[arg(short = 'T', long)]
    pub(crate) no_target_directory: bool,
    /// Read regular files relative to a filesystem block on the source machine.
    #[arg(long, conflicts_with = "recursive")]
    pub(crate) block: Option<BlockId>,
    /// One or more paths on the same machine.
    #[arg(required = true)]
    pub(crate) source: Vec<String>,
    /// A local path, `HOST:path`, or `HOST:`.
    pub(crate) destination: String,
}

#[derive(Args, Default)]
pub(crate) struct SourceFlags {
    /// Read remote source paths literally, including wildcard characters.
    #[arg(long)]
    pub(crate) literal: bool,
    /// Expand remote wildcard patterns even when a bracketed name exists.
    #[arg(long, conflicts_with = "literal")]
    pub(crate) wildcard: bool,
}

impl SourceFlags {
    fn syntax(&self) -> Result<SourceSyntax> {
        match (self.literal, self.wildcard) {
            (false, false) => Ok(SourceSyntax::Automatic),
            (true, false) => Ok(SourceSyntax::Literal),
            (false, true) => Ok(SourceSyntax::Wildcard),
            (true, true) => anyhow::bail!("Use either --literal or --wildcard"),
        }
    }
}

#[derive(Args, Default)]
pub(crate) struct WriteFlags {
    /// Allow regular files to replace existing regular files. For directories, use -r --refresh.
    #[arg(long)]
    pub(crate) replace: bool,
    /// Update changed files, symbolic links and requested modes. Keep unrelated entries.
    #[arg(long, requires = "recursive", conflicts_with = "replace")]
    pub(crate) refresh: bool,
    /// Keep ordinary Unix permissions on regular files and copied directories.
    #[arg(long, conflicts_with = "block")]
    pub(crate) preserve_mode: bool,
    /// Keep absolute links and links that can lead outside the copied tree.
    #[arg(
        long,
        action = clap::ArgAction::SetTrue,
        requires = "recursive",
        conflicts_with_all = ["replace", "block"],
        value_parser = BoolishValueParser::new().map(|confirmed| {
            if confirmed { CopyLinks::AllowExternal } else { CopyLinks::Internal }
        }),
    )]
    allow_external_links: CopyLinks,
}

#[derive(Args, Default)]
pub(crate) struct PathOptions {
    /// Resolve linked parents and an explicitly selected local destination directory.
    #[arg(long, conflicts_with = "block")]
    follow_parents: bool,
    /// Accept owned local destinations writable by one of this account's groups.
    #[arg(long)]
    group_writable: bool,
}

impl PathOptions {
    fn local_path<'a>(&self, name: &'a str) -> Result<Cow<'a, Path>> {
        let path = Path::new(name);
        if self.follow_parents && path.file_name().is_some() {
            return Ok(Cow::Owned(resolve_copy_parent(path)?));
        }
        Ok(Cow::Borrowed(path))
    }

    fn local_destination<'a>(&self, name: &'a str, layout: CopyLayout) -> Result<Cow<'a, Path>> {
        let path = self.local_path(name)?;
        if self.follow_parents && layout != CopyLayout::Exact && path.is_symlink() {
            let resolved = path.canonicalize()?;
            ensure!(
                resolved.is_dir(),
                "Choose a directory link or an ordinary file"
            );
            return Ok(Cow::Owned(resolved));
        }
        Ok(path)
    }
}

impl WriteFlags {
    fn options(&self, recursive: bool) -> Result<CopyOptions> {
        ensure!(
            !(self.replace && recursive),
            "Use -r --refresh to update a directory. Use --replace for regular files"
        );
        let permissions = if self.preserve_mode {
            CopyPermissions::PreserveMode
        } else {
            CopyPermissions::Private
        };
        let attributes = CopyAttributes {
            permissions,
            links: self.allow_external_links,
        };
        match (self.replace, self.refresh, recursive) {
            (false, false, false) => Ok(CopyOptions::Files(FileCopyMode::Reconcile, permissions)),
            (false, false, true) => Ok(CopyOptions::Recursive(TreeCopyMode::Reconcile, attributes)),
            (true, false, false) => Ok(CopyOptions::Files(FileCopyMode::ReplaceFile, permissions)),
            (false, true, true) => Ok(CopyOptions::Recursive(TreeCopyMode::Refresh, attributes)),
            _ => anyhow::bail!("Use refresh with recursive copy and without replace"),
        }
    }
}

enum Cancellation<F, C> {
    Deferred(F),
    Started(Pin<Box<C>>),
}

#[derive(Clone, Copy)]
enum SourceSyntax {
    Automatic,
    Literal,
    Wildcard,
}

impl SourceSyntax {
    fn request(
        self,
        source: &str,
        follow_parents: bool,
    ) -> Option<(SelectionSyntax, SelectionMode)> {
        let wildcard = !matches!(self, Self::Literal) && source.contains(['*', '?', '[']);
        let mode = match (wildcard, follow_parents) {
            (true, false) => SelectionMode::Wildcard,
            (true, true) => SelectionMode::ResolvePrefix,
            (false, true) => SelectionMode::ResolveParent,
            (false, false) => return None,
        };
        let bracket = SelectionSyntax::PreferBracketNames;
        let syntax = if matches!(self, Self::Automatic)
            && source.split('/').any(|part| bracket.prefers_name(part))
        {
            bracket
        } else {
            SelectionSyntax::Wildcard
        };
        Some((syntax, mode))
    }
}

struct SelectedSources<'a> {
    paths: Vec<Cow<'a, str>>,
    expanded: bool,
}

fn select_sources(
    sources: Vec<&str>,
    syntax: SourceSyntax,
    follow_parents: bool,
    mut select: impl FnMut(&str, SelectionSyntax, SelectionMode, usize) -> Result<SelectedPaths>,
) -> Result<SelectedSources<'_>> {
    let mut paths = Vec::new();
    let mut expanded = false;
    for source in sources {
        if let Some((syntax, mode)) = syntax.request(source, follow_parents) {
            let limit = MAX_BATCH_ITEMS - paths.len();
            let matches = select(source.trim_end_matches('/'), syntax, mode, limit)
                .with_context(|| format!("Cannot select remote source {source:?}"))?;
            match matches {
                SelectedPaths::Exact(path) => paths.push(Cow::Owned(path)),
                SelectedPaths::Pattern(matches) => {
                    expanded = true;
                    paths.extend(matches.into_iter().map(Cow::Owned));
                }
            }
        } else {
            paths.push(Cow::Borrowed(source));
        }
        ensure!(
            paths.len() <= MAX_BATCH_ITEMS,
            "Select at most {MAX_BATCH_ITEMS} files"
        );
    }
    Ok(SelectedSources { paths, expanded })
}

fn destinations(
    destination: &Path,
    sources: &[Cow<'_, str>],
    layout: CopyLayout,
) -> Result<Vec<PathBuf>> {
    let directory = layout == CopyLayout::Directory;
    let is_directory = destination_is_directory(destination)?;
    ensure!(
        !directory || is_directory,
        "Choose an existing directory for these sources"
    );
    if !is_directory || layout == CopyLayout::Exact {
        return Ok(vec![destination.to_owned()]);
    }

    sources
        .iter()
        .map(|source| {
            let name = CopyName::from_source_path(source)
                .with_context(|| format!("Cannot download {source:?}"))?
                .as_str();
            Ok(destination.join(name))
        })
        .collect()
}

fn destination_is_directory(path: &Path) -> Result<bool> {
    use kade_paths::transfer::open_copy_directory;
    use rustix::fs::{AtFlags, FileType, statat};
    use rustix::io::Errno;

    let absolute = path::absolute(path)?;
    let Some(name) = absolute.file_name() else {
        open_copy_directory(&absolute)?;
        return Ok(true);
    };
    let parent = absolute.parent().context("Missing destination directory")?;
    let parent = open_copy_directory(parent)?;
    match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => {
            let kind = FileType::from_raw_mode(stat.st_mode);
            ensure!(
                kind != FileType::Symlink,
                "Choose a destination without a symbolic link. Use --follow-parents for a directory link"
            );
            Ok(kind == FileType::Directory)
        }
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(io::Error::from(error).into()),
    }
}

fn hash_field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}

fn upload_targets<'a>(
    sources: &[Cow<'_, str>],
    to: &'a Client,
    path: &'a str,
    private: Option<&Sha256>,
    layout: CopyLayout,
) -> Vec<RemoteTarget<'a>> {
    sources
        .iter()
        .map(|source| {
            private.map_or_else(
                || RemoteTarget::Named {
                    client: to,
                    path: path.strip_suffix('/').unwrap_or(path),
                    layout,
                },
                |private| {
                    let mut hash = private.clone();
                    hash_field(&mut hash, source.as_bytes());
                    RemoteTarget::PrivateCopy(to, CopyKey(hash.finalize().into()))
                },
            )
        })
        .collect()
}
