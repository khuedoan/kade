//! Check file candidates and list directories on the machine that owns the shell.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Maximum entries in a directory or Git worktree list.
pub const LIST_LIMIT: usize = 128;

/// A bounded directory listing from the host. The two lists share one limit.
#[derive(Deserialize, Serialize)]
pub struct Directory {
    /// Canonical path after the host expands the home directory.
    pub path: String,
    /// Sorted directory names relative to the resolved path.
    pub names: Vec<String>,
    /// Sorted file names, absent when the client requested directories only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    /// The host stopped at a scan, entry, or byte limit.
    pub truncated: bool,
}

/// A single name from a host listing, safe to append to its parent.
#[must_use]
pub fn valid_entry(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 255
        && !name.contains('/')
        && !name.chars().any(char::is_control)
}

/// Bound a path from terminal text before lookup or transfer.
#[must_use]
pub fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= 4096 && !path.chars().any(char::is_control)
}

/// A bounded relative path for a directory handle. The handle checks symlink traversal.
#[must_use]
pub fn relative_path(path: &str) -> Option<&Path> {
    use std::path::Component;
    let value = Path::new(path);
    (valid_path(path)
        && value
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)))
    .then_some(value)
}

fn is_local_file(path: &Path) -> io::Result<bool> {
    Ok(path.is_absolute() && path.metadata()?.is_file())
}

/// Check the open file before either a local or remote preview reads its contents.
///
/// # Errors
/// Rejects invalid names, nonregular files, files above the preview limit and file I/O errors.
pub fn open_preview(path: &str, max_bytes: usize) -> Result<(File, usize)> {
    if !valid_path(path) || !Path::new(path).is_absolute() {
        return Err(Error::InvalidPath("preview"));
    }
    if !is_local_file(Path::new(path))? {
        return Err(Error::NotFile);
    }

    let mut options = File::options();
    options.read(true);
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags((OFlags::NONBLOCK | OFlags::NOCTTY).bits().cast_signed());
    }

    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(Error::NotFile);
    }
    let length = usize::try_from(metadata.len())
        .ok()
        .filter(|length| *length <= max_bytes)
        .ok_or(Error::PreviewTooLarge)?;

    Ok((file, length))
}

/// Resolve local file candidates against the directory of the reporting shell.
///
/// # Errors
/// Rejects an invalid index or too many names. Reports access failures for the pointed file and
/// skips missing candidates.
pub fn resolve_files(
    cwd: Option<&Path>,
    paths: &[String],
    pointed: Option<usize>,
    max_candidates: usize,
) -> Result<Vec<(usize, String)>> {
    if pointed.is_some_and(|index| index >= paths.len()) {
        return Err(Error::InvalidIndex);
    }
    if paths.len() > max_candidates {
        return Err(Error::ListLimit("File count"));
    }

    let mut found = Vec::new();

    for (index, name) in paths.iter().enumerate() {
        if !valid_path(name) {
            continue;
        }

        let path = Path::new(name);
        let path = if let Some(rest) = name.strip_prefix("~/") {
            let Ok(home) = crate::home() else {
                continue;
            };

            home.join(rest.trim_start_matches('/'))
        } else if path.is_absolute() {
            path.to_owned()
        } else if let Some(cwd) = cwd {
            cwd.join(path)
        } else {
            continue;
        };

        let path: PathBuf = path.components().collect();
        match is_local_file(&path) {
            Ok(true) => (),
            Err(error)
                if pointed == Some(index)
                    && !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return Err(Error::Lookup(name.clone(), error));
            }
            _ => continue,
        }

        if let Some(path) = path.to_str()
            && valid_path(path)
        {
            found.push((index, path.to_owned()));
        }
    }

    Ok(found)
}

/// List one level on the machine that will start the shell.
///
/// # Errors
/// Returns an error if the directory cannot be resolved, represented as a valid absolute UTF-8
/// path or read.
pub fn list(path: &str, include_files: bool) -> Result<Directory> {
    let root = if path == "~" || path.starts_with("~/") {
        crate::home()?.join(path[1..].trim_start_matches('/'))
    } else {
        PathBuf::from(path)
    };
    if !root.is_absolute() {
        return Err(Error::InvalidPath("directory"));
    }
    let root = crate::canonicalize(root)?;
    let path = root
        .to_str()
        .filter(|path| valid_path(path))
        .ok_or(Error::InvalidPath("directory"))?;

    let mut names = Vec::new();
    let mut files = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;

    for (i, item) in fs::read_dir(&root)?.enumerate() {
        if i == 4096 || names.len() + files.len() >= LIST_LIMIT || bytes >= 3000 {
            truncated = true;
            break;
        }

        let Ok(item) = item else { continue };
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        if !valid_entry(&name) {
            continue;
        }

        let Ok(metadata) = item.path().metadata() else {
            continue;
        };
        let entries = if metadata.is_dir() {
            &mut names
        } else if include_files && metadata.is_file() {
            &mut files
        } else {
            continue;
        };

        bytes += name.len();
        entries.push(name);
    }

    names.sort_unstable();
    files.sort_unstable();

    Ok(Directory {
        path: path.to_owned(),
        names,
        files: include_files.then_some(files),
        truncated,
    })
}

/// List the usable Git checkouts of the repository that owns this directory.
///
/// # Errors
/// Reject an unavailable repository, invalid paths or too many worktrees.
pub fn worktrees(cwd: &Path) -> Result<Vec<String>> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    const MAX_WORKTREE_BYTES: u64 = 1024 * 1024;
    if !cwd.is_absolute() {
        return Err(Error::InvalidPath("working directory"));
    }
    let mut git = Command::new("git")
        .args([
            "--no-optional-locks",
            "worktree",
            "list",
            "--porcelain",
            "-z",
        ])
        .current_dir(cwd)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(Error::GitUnavailable)?;
    let mut bytes = Vec::new();
    let read = git
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing Git output"))?
        .take(MAX_WORKTREE_BYTES + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX_WORKTREE_BYTES {
        drop(git.kill());
    }
    let status = git.wait()?;
    read?;
    if bytes.len() as u64 > MAX_WORKTREE_BYTES {
        return Err(Error::ListLimit("Git worktree output"));
    }
    if !status.success() {
        return Err(Error::GitFailed(status));
    }
    let mut paths = Vec::new();
    let output = str::from_utf8(&bytes).map_err(|_| Error::InvalidPath("Git worktree"))?;
    for entry in output.split("\0\0") {
        let mut fields = entry.split('\0');
        let Some(path) = fields
            .next()
            .and_then(|line| line.strip_prefix("worktree "))
        else {
            continue;
        };
        if fields.any(|line| line == "bare" || line.starts_with("prunable")) {
            continue;
        }
        if !valid_path(path) || !Path::new(path).is_absolute() {
            return Err(Error::InvalidPath("Git worktree"));
        }
        if paths.len() == LIST_LIMIT {
            return Err(Error::ListLimit("Git worktree count"));
        }
        paths.push(path.to_owned());
    }
    Ok(paths)
}

/// Ignore access events. A rescan or backend error invalidates all watched files.
#[cfg(feature = "notify")]
#[must_use]
pub fn watch_filter(
    event: &notify::Result<notify::Event>,
) -> Option<impl Fn(&BTreeSet<PathBuf>) -> bool> {
    let paths = match event {
        Err(_) => &[][..],
        Ok(event) if event.need_rescan() => &[],
        Ok(event) if event.kind.is_access() => return None,
        Ok(event) => event.paths.as_slice(),
    };
    Some(move |files: &BTreeSet<PathBuf>| {
        paths.is_empty()
            || paths
                .iter()
                .any(|path| files.iter().any(|file| file.starts_with(path)))
    })
}

/// Resolve the file, its symlink targets and the nearest existing parent for native watches.
#[must_use]
pub fn watch_inputs(file: &Path) -> BTreeSet<PathBuf> {
    let mut pending = vec![file.to_owned()];
    if let Some(parent) = file.parent() {
        pending.push(parent.to_owned());
    }
    let mut inputs = BTreeSet::new();
    while let Some(path) = pending.pop() {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        let Some(dir) = parent.canonicalize().ok().filter(|p| p.is_dir()) else {
            pending.push(parent.to_owned());
            continue;
        };
        let path = dir.join(name);
        if inputs.insert(path.clone())
            && let Ok(target) = path.read_link()
        {
            pending.push(dir.join(target));
        }
    }
    inputs
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use std::fs;
    use std::io::ErrorKind;

    #[cfg(feature = "notify")]
    #[test]
    fn changes_match_the_file_or_its_ancestors_and_rescans_match_all() {
        use super::watch_filter;
        use notify::event::{AccessKind, Flag};
        use notify::{Event, EventKind};

        let files = ["/project/note.md".into(), "/project".into()].into();
        let matches = |event: Event| watch_filter(&Ok(event)).is_some_and(|filter| filter(&files));
        let edit = |path: &str| Event::new(EventKind::Any).add_path(path.into());
        assert!(matches(edit("/project/note.md")));
        assert!(matches(edit("/project")));
        assert!(!matches(edit("/project/other")));
        assert!(!matches(edit("/project/note.md.tmp")));
        assert!(!matches(Event::new(EventKind::Access(AccessKind::Read))));
        assert!(matches(edit("/project/other").set_flag(Flag::Rescan)));
        assert!(matches(Event::new(EventKind::Any)));
    }

    #[test]
    fn preview_errors_keep_file_type_size_and_io_distinct() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("file");
        let path = file.to_str().unwrap();
        assert!(
            matches!(super::open_preview(path, 3), Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound)
        );
        assert!(matches!(
            super::open_preview(temp.path().to_str().unwrap(), 3),
            Err(Error::NotFile)
        ));
        fs::write(&file, b"abcd")?;
        assert!(matches!(
            super::open_preview(path, 3),
            Err(Error::PreviewTooLarge)
        ));
        assert_eq!(super::open_preview(path, 4)?.1, 4);
        Ok(())
    }

    #[test]
    fn only_directories_are_listed_and_large_lists_are_bounded() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("file"), b"example")?;
        fs::create_dir(temp.path().join("logs"))?;

        let path = temp.path().to_str().unwrap();
        assert_eq!(super::list(path, false)?.names, ["logs"]);
        assert_eq!(super::list(path, true)?.files.unwrap(), ["file"]);

        for n in 0..150 {
            fs::create_dir(temp.path().join(n.to_string()))?;
        }

        let list = super::list(path, false)?;
        assert!(list.truncated);
        assert_eq!(list.names.len(), 128);

        assert!(matches!(
            super::list("../relative", false),
            Err(Error::InvalidPath(_))
        ));

        Ok(())
    }

    #[test]
    fn git_lists_sibling_checkouts_with_spaces() -> anyhow::Result<()> {
        use std::process::Command;
        let dir = tempfile::tempdir()?;
        let repo = dir.path().canonicalize()?;
        let main = repo.join("main");
        let sibling = repo.join("other checkout");
        for args in [
            &["init", "-q", "main"][..],
            &[
                "-C",
                "main",
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "init",
                "--allow-empty",
            ],
            &[
                "-C",
                "main",
                "worktree",
                "add",
                "-q",
                "--detach",
                "../other checkout",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .status()?
                    .success()
            );
        }
        let paths = super::worktrees(&sibling)?;
        assert_eq!(paths, [main.to_str().unwrap(), sibling.to_str().unwrap()]);
        assert!(matches!(super::worktrees(&repo), Err(Error::GitFailed(_))));
        Ok(())
    }
}
