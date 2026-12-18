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

impl Copy {
    pub(super) fn run(&self, server: Option<Selector>) -> Result<ExitCode> {
        let mut last = None;
        let observe = |event: CopyEvent<'_>| match event {
            CopyEvent::Progress {
                index,
                items,
                done,
                total,
            } if self.progress => {
                let percent = (done * 100).checked_div(total).unwrap_or(100);
                if last != Some((index, percent)) {
                    eprintln!("{}/{items}  {percent}%", index + 1);
                    last = Some((index, percent));
                }
            }
            CopyEvent::Saved(path) => {
                let path = path.to_string_lossy();
                if path.contains(display_control) {
                    println!("{path:?}");
                } else {
                    println!("{path}");
                }
            }
            _ => (),
        };
        let interrupted = Cell::new(None);
        let result = self.files.transfer(Selection::Cli(server), observe, || {
            let signal = super::exit_signal()?;
            Ok(async {
                interrupted.set(Some(signal.await));
            })
        });
        match (result, interrupted.get()) {
            (Err(error), Some(status)) => {
                eprintln!("Error: {error:?}");
                Ok(status)
            }
            (result, _) => result.map(|_| ExitCode::SUCCESS),
        }
    }
}

impl Files {
    fn layout(
        &self,
        route: &Route,
        path: &str,
        count: usize,
        wildcard: bool,
    ) -> Result<CopyLayout> {
        let directory = match route {
            Route::Download(_) => path.ends_with(path::is_separator) || matches!(path, "." | ".."),
            Route::Upload { .. } => path.ends_with('/'),
        };
        if self.no_target_directory {
            ensure!(
                count == 1 && !wildcard && !path.is_empty() && !directory,
                "Use -T with one source and an exact destination path"
            );
            return Ok(CopyLayout::Exact);
        }
        if directory || count > 1 || (wildcard && self.recursive) {
            return Ok(CopyLayout::Directory);
        }
        Ok(CopyLayout::Automatic)
    }

    pub(crate) fn transfer<C: Future<Output = ()>>(
        &self,
        selection: Selection<'_>,
        observe: impl FnMut(CopyEvent<'_>),
        cancel: impl FnOnce() -> io::Result<C>,
    ) -> Result<Vec<PathBuf>> {
        let pool = ClientPool::default();
        let result = self.copy(&pool, selection, observe, cancel);
        pool.close();
        result.map_err(copy_diagnostic)
    }

    fn private_batch(&self, from: Option<&Client>, sources: &[&str]) -> Result<Sha256> {
        let mut hash = Sha256::new();
        hash_field(&mut hash, b"kade private copy");
        if let Some(from) = from {
            hash_field(&mut hash, b"remote");
            hash_field(&mut hash, from.target_id().as_str().as_bytes());
        } else {
            hash_field(&mut hash, b"local");
            hash_field(
                &mut hash,
                env::current_dir()?.as_os_str().as_encoded_bytes(),
            );
        }
        hash.update([0, u8::from(self.source_flags.literal)]);
        for source in sources {
            hash_field(&mut hash, source.as_bytes());
        }
        Ok(hash)
    }

    fn select_remote<'a, C: Future<Output = ()>>(
        &self,
        client: &Client,
        sources: Vec<&'a str>,
        syntax: SourceSyntax,
        cancel: impl FnOnce() -> io::Result<C>,
    ) -> Result<(SelectedSources<'a>, Pin<Box<C>>)> {
        let mut stopped = {
            let _guard = client.device().runtime().enter();
            Box::pin(cancel()?)
        };
        let selection = client.file_selection(stopped.as_mut())?;
        let selected = select_sources(
            sources,
            syntax,
            self.paths.follow_parents,
            |pattern, syntax, mode, limit| {
                Ok(selection.select(
                    pattern,
                    syntax,
                    mode,
                    self.recursive,
                    limit,
                    stopped.as_mut(),
                )?)
            },
        )?;
        Ok((selected, stopped))
    }

    fn copy<C: Future<Output = ()>>(
        &self,
        pool: &ClientPool,
        selection: Selection<'_>,
        observe: impl FnMut(CopyEvent<'_>),
        cancel: impl FnOnce() -> io::Result<C>,
    ) -> Result<Vec<PathBuf>> {
        let options = self.write.options(self.recursive)?;
        let syntax = self.source_flags.syntax()?;
        let Plan {
            route,
            sources,
            path,
        } = route::resolve(self, pool, selection)?;
        ensure!(
            !self.paths.group_writable || matches!(route, Route::Download(_)),
            "Use --group-writable for local destinations. For uploads, ask the publisher owner for a --write-group-tree grant"
        );
        let private = (path.is_empty() && matches!(route, Route::Upload { .. }))
            .then(|| self.private_batch(route.publisher(), &sources))
            .transpose()?;
        let selector = route.publisher().filter(|_| {
            sources
                .iter()
                .any(|source| syntax.request(source, self.paths.follow_parents).is_some())
        });
        let (selected, cancellation) = if let Some(client) = selector {
            let (selected, stopped) = self.select_remote(client, sources, syntax, cancel)?;
            (selected, Cancellation::Started(stopped))
        } else {
            let selected = SelectedSources {
                paths: sources.into_iter().map(Cow::Borrowed).collect(),
                expanded: false,
            };
            (selected, Cancellation::Deferred(cancel))
        };
        let matches = selected.paths;
        let layout = self.layout(&route, path, matches.len(), selected.expanded)?;
        let local_sources;
        let local_targets;
        let uploads;
        let relays;
        let downloads;
        let batch = match &route {
            Route::Upload { from, to } => {
                let targets = upload_targets(&matches, to, path, private.as_ref(), layout);
                let sources = matches.iter().map(Cow::as_ref).zip(targets);
                if let Some(client) = from {
                    relays = sources.collect::<Vec<_>>();
                    Transfer::Relay(client, &relays, options)
                } else {
                    local_sources = sources
                        .map(|(source, target)| Ok((self.paths.local_path(source)?, target)))
                        .collect::<Result<Vec<_>>>()?;
                    uploads = local_sources
                        .iter()
                        .map(|(source, target)| (source.as_ref(), *target))
                        .collect::<Vec<_>>();
                    Transfer::Upload(&uploads, options)
                }
            }
            Route::Download(origin) => {
                if let Err(error) = BatchReceiver::Client.reserve_descriptors(matches.len()) {
                    tracing::debug!(%error, "Cannot raise the download file descriptor limit");
                }

                local_targets = destinations(
                    &self.paths.local_destination(path, layout)?,
                    &matches,
                    layout,
                )?;
                downloads = matches
                    .iter()
                    .map(Cow::as_ref)
                    .zip(local_targets.iter().map(PathBuf::as_path))
                    .collect::<Vec<_>>();
                let targets = if self.paths.group_writable {
                    LocalTargets::group_writable(&downloads)
                } else {
                    LocalTargets::new(&downloads)
                };
                match origin {
                    Origin::Machine(client) => Transfer::Download(client, targets, options),
                    Origin::Block(host, block) => {
                        let CopyOptions::Files(mode, CopyPermissions::Private) = options else {
                            anyhow::bail!("Copy regular files from a block to a local path");
                        };
                        Transfer::Block(host, *block, targets, mode)
                    }
                }
            }
        };

        copy_batch(batch, &matches, &route, observe, cancellation)
    }
}

fn copy_diagnostic(error: anyhow::Error) -> anyhow::Error {
    let issue = error.chain().find_map(|cause| {
        let mut file = cause.downcast_ref::<FileError>();
        if let Some(FileError::DownloadPublication { source, .. }) = file {
            file = Some(source.as_ref());
        }
        let io = match file {
            Some(FileError::Io(inner)) => inner,
            _ => cause.downcast_ref::<io::Error>()?,
        };
        CopyIssue::find(io)
    });
    let advice = match issue {
        Some(CopyIssue::LinkedParent) => {
            "Use --follow-parents to resolve the selected directory links"
        }
        Some(CopyIssue::GroupWritable) => {
            "Use --group-writable to accept group writes on this download"
        }
        Some(CopyIssue::DifferentFile) => {
            "Use --replace for files or -r --refresh for a recursive copy"
        }
        Some(CopyIssue::DifferentMember) => "Use -r --refresh to update changed entries",
        None => return error,
    };
    error.context(advice)
}

fn copy_batch<C: Future<Output = ()>>(
    batch: Transfer<'_>,
    matches: &[Cow<'_, str>],
    route: &Route,
    mut observe: impl FnMut(CopyEvent<'_>),
    cancellation: Cancellation<impl FnOnce() -> io::Result<C>, C>,
) -> Result<Vec<PathBuf>> {
    let mut started = None;
    let result = batch.copy(
        |event| {
            if let CopyEvent::Started(index) = event {
                started = Some(index);
            }
            observe(event);
        },
        || match cancellation {
            Cancellation::Deferred(start) => start().map(Box::pin),
            Cancellation::Started(signal) => Ok(signal),
        },
    );
    if let Some(index) = started
        && !matches!(
            &result,
            Err(FileError::UploadCommit(_)
                | FileError::UploadRejected(_)
                | FileError::UploadUnconfirmed(_)
                | FileError::DownloadPublication { .. })
        )
    {
        let operation = match route {
            Route::Upload { from: Some(_), .. } => "relay",
            Route::Upload { from: None, .. } => "upload",
            Route::Download(_) => "download",
        };
        result.with_context(|| {
            format!(
                "Cannot {operation} {:?} (item {} of {})",
                matches[index],
                index + 1,
                matches.len()
            )
        })
    } else {
        Ok(result?)
    }
}
