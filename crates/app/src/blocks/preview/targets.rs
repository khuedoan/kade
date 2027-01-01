use crate::connection::Host;
use anyhow::Result;
use async_channel::{Receiver, Sender};
use kade_protocol::ProcessRef;
use kade_terminal::PreviewCandidate;
use std::collections::HashMap;
use std::sync::Arc;
#[derive(Default)]
pub(super) struct Targets {
    pub paths: Vec<Arc<str>>,
    pub pointed: Option<usize>,
}

pub(super) fn discover(
    host: &Host,
    process: ProcessRef,
    candidates: &[PreviewCandidate],
    cancel: &Receiver<()>,
) -> Result<Targets> {
    let plain = candidates
        .iter()
        .filter(|item| !item.explicit)
        .map(|item| (item.path.as_str(), item.pointed));
    let resolved = match host.resolve_files(process, plain, || cancel.is_closed()) {
        Ok(paths) => paths.into_iter(),
        Err(_)
            if !cancel.is_closed()
                && candidates.iter().any(|item| item.explicit)
                && !candidates.iter().any(|item| item.pointed && !item.explicit) =>
        {
            Vec::new().into_iter()
        }
        Err(error) => return Err(error.into()),
    };

    Ok(targets(candidates, resolved))
}

fn targets(
    candidates: &[PreviewCandidate],
    mut resolved: impl Iterator<Item = Option<String>>,
) -> Targets {
    let mut paths = Vec::new();
    let mut locations = HashMap::new();
    let mut pointed: Option<((bool, usize), usize)> = None;
    for item in candidates {
        let path = if item.explicit {
            item.path.clone()
        } else if let Some(Some(path)) = resolved.next() {
            path
        } else {
            continue;
        };

        let path: Arc<str> = path.into();
        let index = *locations.entry(Arc::clone(&path)).or_insert_with(|| {
            paths.push(path);
            paths.len() - 1
        });

        let priority = (item.explicit, item.path.len());
        if item.pointed && pointed.is_none_or(|(current, _)| priority > current) {
            pointed = Some((priority, index));
        }
    }

    Targets {
        paths,
        pointed: pointed.map(|(_, index)| index),
    }
}

pub(super) fn read(host: &Host, path: &str, progress: &Sender<u8>) -> Result<Vec<u8>> {
    let mut update = super::report_changes(progress);
    Ok(host.read_preview(
        path,
        |done, total| {
            if done < total {
                update(super::percent(done, total));
            }
        },
        progress.closed(),
    )?)
}

#[cfg(test)]
mod tests {
    use super::Host;
    use kade_paths::directories;
    use kade_terminal::Emulator;
    use std::fs;

    #[test]
    fn the_longest_existing_path_under_the_pointer_opens_first() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        for name in ["release", "release notes.pdf"] {
            fs::write(directory.path().join(name), b"preview")?;
        }

        let mut terminal = Emulator::try_new()?;
        terminal.feed(b"release notes.pdf");
        let candidates = terminal.preview_candidates(Some((0, 0)))?;
        let paths = candidates
            .iter()
            .map(|item| item.path.clone())
            .collect::<Vec<_>>();
        let mut resolved = vec![None; paths.len()];
        for (index, path) in
            directories::resolve_files(Some(directory.path()), &paths, None, paths.len())?
        {
            resolved[index] = Some(path);
        }
        let targets = super::targets(&candidates, resolved.into_iter());
        assert_eq!(targets.paths.len(), 2);
        assert_eq!(targets.pointed, Some(0));
        assert!(targets.paths[0].ends_with("release notes.pdf"));

        Ok(())
    }

    #[test]
    fn local_preview_retains_the_read_bytes_and_observes_the_limits() -> anyhow::Result<()> {
        use crate::blocks::preview::content::PreviewFile;
        use crate::components::preview::FilePreview;
        use kade_protocol::filesystem::MAX_MEDIA_PREVIEW_BYTES;

        let root = tempfile::tempdir()?;
        let (progress, _updates) = async_channel::bounded(1);
        let host = Host::directory(root.path())?;
        let read = |path: &str| super::read(&host, path, &progress);
        let path = root.path().join("private-name.txt");
        fs::write(&path, b"first")?;
        let source = path.to_str().unwrap();

        let (snapshot, body) = PreviewFile::load(source, || false, read).unwrap()?;
        assert!(matches!(body, FilePreview::Text(text) if text.as_ref() == "first"));
        fs::write(&path, b"changed")?;
        assert_eq!(&*snapshot.bytes, b"first");
        let local = snapshot.viewer_copy()?;
        assert_eq!(fs::read(&local)?, b"first");
        assert_eq!(read(source)?, b"changed");
        read(root.path().to_str().unwrap()).expect_err("directories are not preview files");
        read("./relative.txt").expect_err("only resolved paths can be read");

        let file = fs::File::create(&path)?;
        file.set_len(MAX_MEDIA_PREVIEW_BYTES as u64)?;
        assert_eq!(read(source)?.len(), MAX_MEDIA_PREVIEW_BYTES);
        file.set_len(MAX_MEDIA_PREVIEW_BYTES as u64 + 1)?;
        read(source).expect_err("the media limit still applies to local files");

        Ok(())
    }
}
