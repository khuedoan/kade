//! Publish file URLs only after each private copy is complete.

use super::drag::{self, FileDrag};
use super::{content, download};
use crate::window::Desktop;
use anyhow::{Context as _, Result, ensure};
use gpui::Context;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSURL};
use std::iter;
use std::path::Path;

fn write_files<'a>(board: &NSPasteboard, paths: impl Iterator<Item = &'a Path>) -> Result<()> {
    let urls = paths
        .map(|path| NSURL::from_file_path(path).context("Invalid file URL"))
        .collect::<Result<Vec<_>>>()?;
    ensure!(!urls.is_empty(), "No files to copy");
    let items = urls
        .iter()
        .map(|url| ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&**url))
        .collect::<Vec<_>>();
    board.clearContents();
    ensure!(
        board.writeObjects(&NSArray::from_slice(&items)),
        "Clipboard unavailable"
    );
    Ok(())
}

impl Desktop {
    pub(super) fn copy_document(&mut self, file: FileDrag, cx: &mut Context<Self>) {
        let board = NSPasteboard::generalPasteboard();
        if let FileDrag::Remote(source, None) = file {
            let (scratch, target) = match drag::private_copy(source.name()) {
                Ok(target) => target,
                Err(error) => return self.feedback.show(format!("Cannot copy file. {error}"), cx),
            };
            let revision = board.changeCount();
            self.feedback.track_download(
                target,
                move |path, progress| {
                    download::download(
                        &source.client,
                        &source.path,
                        path,
                        source.directory,
                        progress,
                    )
                },
                move |feedback, path, _, cx| {
                    if board.changeCount() != revision {
                        return feedback.show("Clipboard changed. Copy the file again.", cx);
                    }
                    match write_files(&board, iter::once(path.as_ref())) {
                        Ok(()) => {
                            content::keep_until_quit(scratch, cx);
                            feedback.show("File copied", cx);
                        }
                        Err(error) => feedback.show(format!("Cannot copy file. {error}"), cx),
                    }
                },
                cx,
            );
            return;
        }
        match file.prepare().and_then(|(paths, scratch)| {
            write_files(
                &board,
                paths.entries().iter().map(|(path, _)| path.as_path()),
            )?;
            Ok(scratch)
        }) {
            Ok(scratch) => {
                if let Some(scratch) = scratch {
                    content::keep_until_quit(scratch, cx);
                }
                self.feedback.show("File copied", cx);
            }
            Err(error) => self.feedback.show(format!("Cannot copy file. {error}"), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NSPasteboard, NSURL, Result, write_files};
    use objc2_foundation::ns_string;
    use std::fs;
    use std::os::unix::fs::MetadataExt as _;

    #[test]
    fn a_private_pasteboard_preserves_file_order_spaces_and_folders() -> Result<()> {
        let root = tempfile::tempdir()?;
        let paths = [root.path().join("notes #1"), root.path().join("dữ liệu")];
        fs::write(&paths[0], b"data")?;
        fs::create_dir(&paths[1])?;
        let board = NSPasteboard::pasteboardWithUniqueName();
        write_files(&board, paths.iter().map(AsRef::as_ref))?;
        let entries = board.pasteboardItems().unwrap();
        assert_eq!(entries.count(), paths.len());
        for (index, expected) in paths.iter().enumerate() {
            let value = entries
                .objectAtIndex(index)
                .stringForType(ns_string!("public.file-url"))
                .unwrap();
            let url = NSURL::URLWithString(&value).unwrap();
            let actual = fs::metadata(url.to_file_path().unwrap())?;
            let expected = fs::metadata(expected)?;
            assert_eq!(
                (actual.dev(), actual.ino()),
                (expected.dev(), expected.ino())
            );
        }
        board.clearContents();
        Ok(())
    }
}
