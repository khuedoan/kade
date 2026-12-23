use super::native_view;
use gpui::{App, AppContext as _, Global, Window};
use kade_client::handoff::{HandoffHost, LocalPublisher, PaneHandoff};
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{AnyThread as _, Encode as _, Encoding, sel};
use objc2_foundation::{NSDictionary, NSSet, NSString, NSUserActivity, ns_string};
use std::ffi::c_void;
use std::time::{Duration, Instant};

type Callback =
    extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSUserActivity, *const c_void) -> Bool;

const CONTINUE_TIMEOUT: Duration = Duration::from_secs(8);

struct PublishedWorkspace(Option<LocalPublisher>);

impl Global for PublishedWorkspace {}

enum Continue {
    Opened,
    Waiting,
    Unavailable,
}
