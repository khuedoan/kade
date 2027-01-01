use super::FileView;
use crate::components::feedback::Feedback;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use async_channel::Sender;
use gpui::Context;
use kade_client::connection::Client;
use kade_client::files::{CopyEvent, CopyOptions, LocalTargets, Transfer};
use kade_preview::navigation::Selection;
use std::path::Path;
use std::sync::Arc;

pub(super) fn download(
    client: &Client,
    source: &str,
    destination: &Path,
    recursive: bool,
    progress: &Sender<u8>,
) -> anyhow::Result<()> {
    let mut update = super::report_changes(progress);
    Transfer::Download(
        client,
        LocalTargets::new(&[(source, destination)]),
        CopyOptions::new(recursive),
    )
    .copy(
        |event| {
            if let CopyEvent::Progress { done, total, .. } = event {
                update(super::percent(done, total));
            }
        },
        || Ok(progress.closed()),
    )?;
    Ok(())
}

impl Desktop {
    fn save_file(
        source: Arc<str>,
        write: impl FnOnce(&str, &Path, &Sender<u8>) -> anyhow::Result<()> + Send + 'static,
        cx: &Context<Self>,
    ) {
        let folder = kade_paths::downloads();
        let chosen = cx.prompt_for_new_path(
            folder.as_deref().unwrap_or_else(|| Path::new(".")),
            source.rsplit('/').next(),
        );
        Self::on_ready(cx, async move { chosen.await? }, move |app, result, cx| {
            let destination = match result {
                Ok(None) => return,
                Ok(Some(path)) => path,
                Err(error) => {
                    return app
                        .feedback
                        .show(format!("Cannot select a path. {error}"), cx);
                }
            };

            app.feedback.track_download(
                destination,
                move |path, progress| write(&source, path, progress),
                Feedback::saved,
                cx,
            );
        })
        .detach();
    }
}

impl WorkspaceView {
    pub(crate) fn save_host_file(&self, source: Arc<str>, cx: &Context<Desktop>) {
        let Some(client) = self.host().remote_client() else {
            return;
        };
        let client = Arc::clone(client);
        Desktop::save_file(
            source,
            move |path, destination, progress| download(&client, path, destination, true, progress),
            cx,
        );
    }

    pub(super) fn save_document(&self, selected: &Selection<FileView>, cx: &Context<Desktop>) {
        use std::io::Write as _;

        let path = Arc::clone(selected.path());
        let Some(bytes) = selected.view.read(cx).bytes() else {
            self.save_host_file(path, cx);
            return;
        };

        let bytes = Arc::clone(bytes);
        Desktop::save_file(
            path,
            move |_, path, progress| {
                let parent = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));

                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                file.write_all(&bytes)?;
                file.as_file().sync_all()?;
                if !progress.is_closed() {
                    file.persist_noclobber(path)?;
                }
                Ok(())
            },
            cx,
        );
    }
}
