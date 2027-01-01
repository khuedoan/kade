//! Exercise the same receiver and task lifetime as a native preview, with in-memory bytes.

use super::Document;
use crate::components::preview::FilePreview;
use crate::workspace::grid::PaneClock;
use async_channel::{Receiver, Sender};
use gpui::{AppContext as _, Entity, TestAppContext};
use kade_preview::navigation::{Selection, Step};
use std::sync::Arc;
use std::time::Duration;

fn pending_document(
    cx: &mut gpui::App,
    path: &str,
    text: &'static str,
) -> (Entity<Document>, Receiver<Sender<u8>>) {
    let (hold, waiting) = async_channel::bounded(1);
    let document = cx.new(|cx| {
        Document::load(
            path.into(),
            move |_, progress| {
                hold.try_send(progress.clone()).expect("first sender");
                Ok(text.as_bytes().to_vec())
            },
            cx,
        )
    });
    (document, waiting)
}

fn pending(cx: &TestAppContext, path: &str, text: &'static str) -> (Entity<Document>, Sender<u8>) {
    let (document, waiting) = cx.update(|cx| pending_document(cx, path, text));
    cx.run_until_parked();
    (document, waiting.try_recv().expect("read started"))
}

#[cfg(debug_assertions)]
impl super::FileView {
    pub(crate) fn looping_gif(cx: &mut gpui::Context<super::Desktop>) -> Self {
        Self::sample("loop.gif", &animation_bytes(), cx)
    }

    pub(crate) fn pending(
        path: &str,
        cx: &mut gpui::Context<super::Desktop>,
    ) -> (Self, Receiver<Sender<u8>>) {
        let (document, waiting) = pending_document(cx, path, "done");
        (Self::observe(document, cx), waiting)
    }
}

fn check_text(document: &Entity<Document>, cx: &TestAppContext, expected: &str) {
    cx.update(|cx| {
        let view = document.read(cx);
        let FilePreview::Text(actual) = &view.content else {
            panic!("expected text for {expected}");
        };
        assert_eq!(actual.as_str(), expected, "wrong displayed text");
        assert_eq!(
            view.bytes().expect("original bytes").as_slice(),
            expected.as_bytes(),
            "wrong saved bytes"
        );
    });
}

#[gpui::test]
fn simultaneous_documents_finish_in_reverse_order(cx: &TestAppContext) {
    let (first, first_read) = pending(cx, "/note.txt", "first");
    let (second, second_read) = pending(cx, "/note.txt", "second");
    first_read.try_send(31).expect("active first document");
    drop(second_read);
    cx.run_until_parked();

    cx.update(|cx| {
        assert!(matches!(
            &first.read(cx).content,
            FilePreview::Downloading(31)
        ));
        assert!(first.read(cx).bytes().is_none());
    });
    check_text(&second, cx, "second");

    drop(first_read);
    cx.run_until_parked();
    check_text(&first, cx, "first");
    check_text(&second, cx, "second");
}

#[gpui::test]
fn returning_to_the_same_path_drops_old_operations(cx: &TestAppContext) {
    let paths = Arc::from([Arc::from("/note.txt"), Arc::from("/other.txt")]);
    let (first, old) = pending(cx, "/note.txt", "stale");
    let old_view = first.downgrade();
    let mut selected = Selection::open(paths, 0, |_| first).expect("first file");

    let (other, middle) = pending(cx, "/other.txt", "middle");
    assert!(selected.step(Step::Next, |_| other));
    let (latest, current) = pending(cx, "/note.txt", "latest");
    assert!(cx.update(|_| selected.step(Step::Previous, |_| latest)));
    cx.run_until_parked();
    assert!(
        old_view.upgrade().is_none(),
        "the worker retained its document"
    );
    assert!(
        old.is_closed() && middle.is_closed(),
        "discarded reads are still live"
    );
    assert!(!current.is_closed());
    drop(current);
    cx.run_until_parked();
    assert_eq!(selected.path().as_ref(), "/note.txt");
    check_text(&selected.view, cx, "latest");

    let (closing, held) = pending(cx, "/other.txt", "must not display");
    assert!(selected.step(Step::Next, |_| closing));
    cx.update(|_| drop(selected));
    cx.run_until_parked();
    assert!(held.is_closed(), "closing did not cancel the read");
}

fn animation_bytes() -> Vec<u8> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba, RgbaImage};

    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder.set_repeat(Repeat::Infinite).expect("loop");
        for red in [0, 255] {
            let pixels = RgbaImage::from_pixel(1, 1, Rgba([red, 0, 0, 255]));
            let delay = Delay::from_numer_denom_ms(40, 1);
            encoder
                .encode_frame(Frame::from_parts(pixels, 0, 0, delay))
                .expect("frame");
        }
    }
    bytes
}

#[gpui::test]
fn animation_belongs_to_the_document_that_started_it(cx: &mut TestAppContext) {
    let clock = cx.update(PaneClock::new);
    let animation =
        cx.new(|cx| Document::load("loop.gif".into(), |_, _| Ok(animation_bytes()), cx));
    let (other, finish) = pending(cx, "/note.txt", "text");
    drop(finish);
    cx.run_until_parked();
    let frame = |cx: &TestAppContext| {
        cx.update(|cx| {
            let FilePreview::Image { frame, .. } =
                animation.read(cx).present(&mut clock.frame(true))
            else {
                panic!("expected an animated preview");
            };
            frame
        })
    };
    assert_eq!(frame(cx), 0);
    cx.executor().advance_clock(Duration::from_millis(41));
    cx.run_until_parked();
    assert_eq!(frame(cx), 1);
    check_text(&other, cx, "text");

    let closed = animation.downgrade();
    cx.update(|_| drop(animation));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(
        closed.upgrade().is_none(),
        "animation retained the document"
    );
    check_text(&other, cx, "text");
}

#[gpui::test]
fn live_document_follows_edits_atomic_saves_and_recreation(cx: &TestAppContext) {
    use crate::connection::Host;
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "one").unwrap();
    let host = Host::directory(dir.path()).unwrap();
    let (tx, changes) = async_channel::bounded(1);
    tx.try_send(()).unwrap();
    let document = cx.update(|cx| {
        cx.new(|cx| Document::watch(changes, None, host, file.to_str().unwrap().into(), cx))
    });
    cx.run_until_parked();
    let wait = |expected: Option<&str>| {
        tx.try_send(()).unwrap();
        cx.run_until_parked();
        if let Some(text) = expected {
            check_text(&document, cx, text);
        } else {
            cx.update(|cx| {
                let view = document.read(cx);
                assert!(matches!(view.content, FilePreview::Unavailable(_)));
                assert!(view.bytes().is_none());
            });
        }
    };
    check_text(&document, cx, "one");
    cx.update(|cx| document.update(cx, |doc, _| doc.viewer = super::Viewer::Ready(file.clone())));
    cx.run_until_parked();
    cx.update(|cx| assert!(matches!(document.read(cx).viewer, super::Viewer::Ready(_))));
    fs::write(&file, "two").unwrap();
    wait(Some("two"));
    cx.update(|cx| assert!(matches!(document.read(cx).viewer, super::Viewer::New)));
    let tmp = dir.path().join("new");
    fs::write(&tmp, "new").unwrap();
    fs::rename(tmp, &file).unwrap();
    wait(Some("new"));
    fs::remove_file(&file).unwrap();
    wait(None);
    fs::write(file, "back").unwrap();
    wait(Some("back"));
}

#[gpui::test]
fn change_during_download_suppresses_the_stale_result(cx: &TestAppContext) {
    let (tx, changes) = async_channel::bounded(1);
    let pending = changes.clone();
    let doc = cx.update(|cx| {
        cx.new(|cx| {
            Document::new(Document::read_file(
                "note.md".into(),
                move |_, _| {
                    tx.try_send(()).unwrap();
                    assert!(tx.try_send(()).unwrap_err().is_full());
                    Ok(b"stale".to_vec())
                },
                Some(pending),
                cx,
            ))
        })
    });
    cx.run_until_parked();
    cx.update(|cx| assert!(doc.read(cx).bytes().is_none()));
    assert_eq!(changes.len(), 1);
}
