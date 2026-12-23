//! Receive folder URLs from `AppKit` and Finder Services.

use super::{Destination, OpenFolder, OpenRequest};
use anyhow::{Context as _, Result, ensure};
use async_channel::Sender;
use objc2::rc::Retained;
use objc2::{
    ClassType as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{NSApplication, NSPasteboard};
use objc2_foundation::{NSArray, NSObject, NSString, NSURL};

define_class!(
    // SAFETY: AppKit invokes Services on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KadeFolderServices"]
    #[ivars = Sender<OpenRequest>]
    pub(super) struct FolderServices;

    impl FolderServices {
        #[unsafe(method(newTabAtFolder:userData:error:))]
        fn new_tab(
            &self,
            board: &NSPasteboard,
            _user_data: Option<&NSString>,
            error: *mut *mut NSString,
        ) {
            self.receive(board, Destination::Tab, error);
        }

        #[unsafe(method(newSessionAtFolder:userData:error:))]
        fn new_session(
            &self,
            board: &NSPasteboard,
            _user_data: Option<&NSString>,
            error: *mut *mut NSString,
        ) {
            self.receive(board, Destination::Session, error);
        }
    }
);

impl FolderServices {
    pub(super) fn install(sender: Sender<OpenRequest>) -> Retained<Self> {
        let mtm = MainThreadMarker::new().expect("GPUI runs on the main thread");
        let provider = Self::alloc(mtm).set_ivars(sender);
        #[expect(unsafe_code, reason = "NSObject initializes the Services provider")]
        // SAFETY: The allocated object's Rust state is initialized.
        let provider: Retained<Self> = unsafe { msg_send![super(provider), init] };

        #[expect(unsafe_code, reason = "AppKit accepts an untyped Services provider")]
        // SAFETY: The provider implements both selectors declared in the bundle.
        unsafe {
            NSApplication::sharedApplication(mtm).setServicesProvider(Some(&provider));
        }
        provider
    }

    fn receive(&self, board: &NSPasteboard, destination: Destination, error: *mut *mut NSString) {
        if let Err(problem) = pasteboard_folder(board, destination)
            .and_then(|request| send(self.ivars(), OpenRequest::Folder(request)))
            && !error.is_null()
        {
            let message = NSString::from_str(&problem.to_string());
            #[expect(
                unsafe_code,
                reason = "The Services ABI returns errors via NSString **"
            )]
            // SAFETY: AppKit supplies a writable out slot when it requests an error message.
            unsafe {
                error.write(Retained::autorelease_ptr(message));
            }
        }
    }
}

pub(super) fn open_urls(urls: &[String]) -> Result<OpenFolder> {
    let [url] = urls else {
        anyhow::bail!("Select one folder");
    };
    let url = NSURL::URLWithString(&NSString::from_str(url)).context("Invalid folder URL")?;
    OpenFolder::from_url(&url, Destination::Tab)
}

pub(super) fn pasteboard_folder(
    board: &NSPasteboard,
    destination: Destination,
) -> Result<OpenFolder> {
    ensure!(
        board
            .pasteboardItems()
            .is_none_or(|items| items.count() == 1),
        "Select one folder"
    );

    let classes = NSArray::from_slice(&[NSURL::class()]);
    #[expect(
        unsafe_code,
        reason = "AppKit accepts an array of pasteboard-reading classes"
    )]
    // SAFETY: NSURL conforms to NSPasteboardReading. No custom options are passed.
    let objects = unsafe { board.readObjectsForClasses_options(&classes, None) }
        .filter(|objects| objects.count() == 1)
        .context("Select one folder")?;
    let url = objects
        .objectAtIndex(0)
        .downcast::<NSURL>()
        .ok()
        .context("Expected a folder URL")?;
    OpenFolder::from_url(&url, destination)
}

pub(super) fn send(sender: &Sender<OpenRequest>, request: OpenRequest) -> Result<()> {
    sender
        .try_send(request)
        .map_err(|_| anyhow::anyhow!("Cannot accept the open request"))
}
