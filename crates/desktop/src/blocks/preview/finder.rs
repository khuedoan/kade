//! Finder chooses the destination before a remote file or directory starts to download.

use super::download;
use super::drag::RemoteFile;
use crate::platform::macos;
use crate::window::Desktop;
use anyhow::{Context as _, Result};
use block2::{DynBlock, RcBlock};
use gpui::{App, AsyncApp, WeakEntity, Window};
use kade_protocol::filesystem::CopyName;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSFilePromiseProvider, NSFilePromiseProviderDelegate, NSImage,
};
use objc2_foundation::{
    NSArray, NSError, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    ns_string,
};
use std::ptr;

struct Pending {
    file: RemoteFile,
    desktop: WeakEntity<Desktop>,
    app: AsyncApp,
}

struct Completion(Option<RcBlock<dyn Fn(*mut NSError)>>);

impl Completion {
    fn success(mut self) {
        if let Some(finish) = self.0.take() {
            finish.call((ptr::null_mut(),));
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if let Some(finish) = self.0.take() {
            #[expect(unsafe_code, reason = "Cocoa takes an optional user info dictionary")]
            // SAFETY: The error has no user info. Its owner lives through the synchronous callback.
            let error = unsafe {
                NSError::errorWithDomain_code_userInfo(ns_string!("KadeFileTransfer"), 1, None)
            };
            finish.call((Retained::as_ptr(&error).cast_mut(),));
        }
    }
}

define_class!(
    // SAFETY: AppKit runs drag callbacks and the default file promise queue on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KadeFilePromise"]
    #[ivars = Pending]
    struct FilePromise;

    // SAFETY: NSObject supplies the required methods.
    unsafe impl NSObjectProtocol for FilePromise {}

    // SAFETY: AppKit owns the session. The source allows copying only.
    unsafe impl NSDraggingSource for FilePromise {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn allowed_drag_operations(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }

    // SAFETY: AppKit calls these methods on the main queue. Completion owns a copy of the block.
    unsafe impl NSFilePromiseProviderDelegate for FilePromise {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn proposed_name(
            &self,
            _provider: &NSFilePromiseProvider,
            _kind: &NSString,
        ) -> Retained<NSString> {
            NSString::from_str(self.ivars().file.name())
        }

        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write_promise(
            &self,
            _provider: &NSFilePromiseProvider,
            url: &NSURL,
            finish: &DynBlock<dyn Fn(*mut NSError)>,
        ) {
            let completion = Completion(Some(finish.copy()));
            let Some(target) = url.to_file_path().filter(|path| path.is_absolute()) else {
                return;
            };
            let pending = self.ivars();
            let source = pending.file.clone();
            let desktop = pending.desktop.clone();
            pending
                .app
                .spawn(async move |cx| {
                    let Some(view) = desktop.upgrade() else {
                        return;
                    };
                    view.update(cx, |app, cx| {
                        app.feedback.track_download(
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
                            move |feedback, path, directory, cx| {
                                completion.success();
                                feedback.saved(path, directory, cx);
                            },
                            cx,
                        );
                    });
                })
                .detach();
        }
    }
);

fn provider(
    file: &RemoteFile,
    desktop: WeakEntity<Desktop>,
    mtm: MainThreadMarker,
    cx: &App,
) -> (Retained<NSFilePromiseProvider>, Retained<FilePromise>) {
    let kind = if file.directory {
        ns_string!("public.folder")
    } else {
        ns_string!("public.data")
    };
    let delegate = FilePromise::alloc(mtm).set_ivars(Pending {
        file: file.clone(),
        desktop,
        app: cx.to_async(),
    });
    #[expect(unsafe_code, reason = "NSObject initializes the registered subclass")]
    // SAFETY: All Rust fields are initialized. NSObject's init returns the retained receiver.
    let delegate: Retained<FilePromise> = unsafe { msg_send![super(delegate), init] };
    let provider = NSFilePromiseProvider::initWithFileType_delegate(
        NSFilePromiseProvider::alloc(),
        kind,
        ProtocolObject::from_ref(&*delegate),
    );
    #[expect(unsafe_code, reason = "AppKit stores arbitrary objects as user info")]
    // SAFETY: userInfo retains the weak delegate. The delegate does not own the provider.
    unsafe {
        provider.setUserInfo(Some(&delegate));
    }
    (provider, delegate)
}

pub(super) fn promise(
    file: &RemoteFile,
    desktop: WeakEntity<Desktop>,
    window: &Window,
    cx: &App,
) -> Result<()> {
    CopyName::parse(file.name())?;
    let mtm = MainThreadMarker::new().context("A drag requires the main thread")?;
    let view = macos::native_view(window).context("No native window")?;
    let event = NSApplication::sharedApplication(mtm)
        .currentEvent()
        .context("No drag event")?;
    let point = view.convertPoint_fromView(event.locationInWindow(), None);
    let symbol = if file.directory {
        ns_string!("folder")
    } else {
        ns_string!("doc")
    };
    let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(symbol, None)
        .context("Missing drag icon")?;
    let (provider, delegate) = provider(file, desktop, mtm, cx);
    let item = NSDraggingItem::initWithPasteboardWriter(
        NSDraggingItem::alloc(),
        ProtocolObject::from_ref(&*provider),
    );
    let frame = NSRect::new(
        NSPoint::new(point.x - 12., point.y - 12.),
        NSSize::new(24., 24.),
    );
    #[expect(unsafe_code, reason = "AppKit takes untyped image contents")]
    // SAFETY: The drag item receives an NSImage and a finite frame in view coordinates.
    unsafe {
        item.setDraggingFrame_contents(frame, Some(&icon));
    }
    view.beginDraggingSessionWithItems_event_source(
        &NSArray::from_slice(&[&*item]),
        &event,
        ProtocolObject::from_ref(&*delegate),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Completion, NSError, RcBlock};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn finder_receives_one_completion_on_success_or_cancellation() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let record = Rc::clone(&events);
        let finish =
            RcBlock::new(move |error: *mut NSError| record.borrow_mut().push(error.is_null()));
        Completion(Some(finish.clone())).success();
        drop(Completion(Some(finish)));
        assert_eq!(*events.borrow(), [true, false]);
    }
}
