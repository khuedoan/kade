use super::native_view;
use crate::window::Desktop;
use async_channel::{Receiver, Sender};
use gpui::{App, AppContext as _, Global, Window};
use kade_client::handoff::{HandoffHost, LocalPublisher, PaneHandoff};
use kade_client::host::Host;
use kade_client::terminal::ScreenStatus;
use objc2::ffi::class_addMethod;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{AnyThread as _, Encode as _, Encoding, sel};
use objc2_foundation::{NSDictionary, NSSet, NSString, NSUserActivity, ns_string};
use std::cell::OnceCell;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use std::{mem, ptr};

thread_local! {
    static INCOMING: OnceCell<Sender<Option<PaneHandoff>>> = const { OnceCell::new() };
}

type Callback =
    extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, &NSUserActivity, *const c_void) -> Bool;

const CONTINUE_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) fn register() -> Option<Receiver<Option<PaneHandoff>>> {
    let Some(delegate) = AnyClass::get(c"GPUIApplicationDelegate") else {
        tracing::warn!("The Kade application delegate cannot receive Handoff");
        return None;
    };

    let method = sel!(application:continueUserActivity:restorationHandler:);
    let signature = if Bool::ENCODING == Encoding::Bool {
        c"B@:@@@?"
    } else {
        c"c@:@@@?"
    };

    #[expect(
        unsafe_code,
        reason = "The Objective-C runtime uses an erased function type"
    )]
    // SAFETY: class_addMethod uses the pointer with the callback's original ABI.
    let implementation = unsafe { mem::transmute::<Callback, Imp>(receive) };
    #[expect(
        unsafe_code,
        reason = "Add an optional AppKit callback to GPUI's delegate"
    )]
    // SAFETY: The selector and encoding match NSApplicationDelegate. AppKit calls
    // this method on the main thread. GPUI still owns the delegate and its state.
    let added = unsafe {
        class_addMethod(
            ptr::from_ref(delegate).cast_mut(),
            method,
            implementation,
            signature.as_ptr(),
        )
        .as_bool()
    };
    if !added {
        tracing::warn!("The Kade application delegate already has a Handoff callback");
        return None;
    }

    let (sender, receiver) = async_channel::bounded(1);
    INCOMING.with(|incoming| {
        incoming.set(sender).expect("one application");
    });
    Some(receiver)
}

extern "C-unwind" fn receive(
    _: &AnyObject,
    _: Sel,
    _: &AnyObject,
    activity: &NSUserActivity,
    _: *const c_void,
) -> Bool {
    if !activity
        .activityType()
        .isEqualToString(&NSString::from_str(PaneHandoff::ACTIVITY))
    {
        return Bool::NO;
    }

    INCOMING.with(|incoming| {
        Bool::new(
            incoming
                .get()
                .is_some_and(|sender| sender.force_send(decode(activity)).is_ok()),
        )
    })
}

fn activity_target(activity: &NSUserActivity) -> Option<Retained<NSString>> {
    activity
        .userInfo()?
        .objectForKey(&NSString::from_str(PaneHandoff::KEY))?
        .downcast::<NSString>()
        .ok()
}

fn decode(activity: &NSUserActivity) -> Option<PaneHandoff> {
    activity_target(activity)?.to_string().parse().ok()
}

fn make_activity(value: &NSString) -> Retained<NSUserActivity> {
    let activity = NSUserActivity::initWithActivityType(
        NSUserActivity::alloc(),
        &NSString::from_str(PaneHandoff::ACTIVITY),
    );
    activity.setTitle(Some(ns_string!("Continue Kade Terminal")));
    activity.setEligibleForHandoff(true);
    activity.setEligibleForSearch(false);
    activity.setEligibleForPublicIndexing(false);

    let key = NSString::from_str(PaneHandoff::KEY);
    let info = NSDictionary::from_slices(&[&*key], &[value]);
    activity.setRequiredUserInfoKeys(Some(&NSSet::from_slice(&[&*key])));
    #[expect(
        unsafe_code,
        reason = "Foundation's userInfo API uses an untyped dictionary"
    )]
    // SAFETY: Erasing the generic parameters preserves the NSDictionary instance.
    let info = unsafe { Retained::cast_unchecked::<NSDictionary>(info) };
    #[expect(
        unsafe_code,
        reason = "Foundation requires property-list values in userInfo"
    )]
    // SAFETY: The dictionary contains one NSString key and one NSString value.
    unsafe {
        activity.addUserInfoEntriesFromDictionary(&info);
    }
    activity.setNeedsSave(true);
    activity
}

struct PublishedWorkspace(Option<LocalPublisher>);

impl Global for PublishedWorkspace {}

pub(crate) fn advertise(app: &Desktop, w: &Window, cx: &App) {
    let workspace = &app.workspace;
    if !workspace.view().native_io() || !app.machines.access.remote() {
        return;
    }

    let Some(window) = native_view(w).and_then(|view| view.window()) else {
        return;
    };
    let host = workspace.host();
    let publisher = cx.try_global::<PublishedWorkspace>();
    let handoff_host = HandoffHost::remote(host).or_else(|| publisher?.0.as_ref()?.host(host));
    let target = workspace
        .focused_pane()
        .and_then(|id| workspace.panes().get(&id))
        .filter(|pane| matches!(pane.status, ScreenStatus::Live))
        .and_then(|pane| PaneHandoff::current(handoff_host?, workspace.catalog(), pane.process?))
        .map(|target| NSString::from_str(&target.to_string()));
    let previous = window.userActivity();
    if previous.as_deref().and_then(activity_target) == target {
        return;
    }

    if let Some(activity) = previous {
        activity.invalidate();
    }
    let activity = target.as_deref().map(make_activity);
    window.setUserActivity(activity.as_deref());
}

enum Continue {
    Opened,
    Waiting,
    Unavailable,
}

fn destination<'a>(host: &'a Host, local: Option<&'a LocalPublisher>) -> Option<HandoffHost<'a>> {
    local.map_or_else(
        || HandoffHost::remote(host),
        |publisher| publisher.host(host),
    )
}
