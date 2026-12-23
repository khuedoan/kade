//! Pass in-process App Intents to the existing native request owners.

use super::{Destination, OpenFolder, OpenRequest};
use crate::platform::macos::scripting::ShortcutScript;
use anyhow::{Context as _, Result, ensure};
use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, Message as _, msg_send};
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};

type Value = Retained<AnyObject>;
type Arguments = NSDictionary<NSString, AnyObject>;
type Complete = dyn Fn(*const AnyObject, *const NSString);

pub(super) struct Shortcut {
    action: Action,
    complete: RcBlock<Complete>,
}

enum Action {
    Script(ShortcutScript),
    Folders(Vec<OpenFolder>),
}
