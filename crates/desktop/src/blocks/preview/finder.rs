//! Finder chooses the destination before a remote file or directory starts to download.

use super::download;
use super::drag::RemoteFile;
use crate::window::Desktop;
use anyhow::{Context as _, Result};
use block2::{DynBlock, RcBlock};
use gpui::{App, AsyncApp, WeakEntity, Window};
use objc2::{
    AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_foundation::{
    NSArray, NSError, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
    ns_string,
};

struct Pending {
    file: RemoteFile,
    desktop: WeakEntity<Desktop>,
    app: AsyncApp,
}

struct Completion(Option<RcBlock<dyn Fn(*mut NSError)>>);
