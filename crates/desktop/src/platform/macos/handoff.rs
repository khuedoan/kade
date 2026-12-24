use super::{front_window, native_view};
use crate::hosts::{HostDeck, activate};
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

fn open(cx: &mut App, target: &PaneHandoff, publisher: Option<&LocalPublisher>) -> Continue {
    if let Some(publisher) = publisher.filter(|publisher| publisher.peer() == target.peer()) {
        match open_views(cx, target, Some(publisher)) {
            Continue::Unavailable => {}
            status => return status,
        }
    }
    open_views(cx, target, None)
}

fn open_views(cx: &mut App, target: &PaneHandoff, local: Option<&LocalPublisher>) -> Continue {
    let handles = cx
        .window_stack()
        .unwrap_or_default()
        .into_iter()
        .chain(cx.windows());
    let mut waiting = cx.windows().is_empty();
    for window in handles.filter_map(|window| window.downcast::<HostDeck>()) {
        let status = window.update(cx, |deck, w, cx| {
            let Some(view) = deck
                .machines(cx)
                .find(|view| {
                    let app = view.read(cx);
                    app.workspace.view().native_io()
                        && app.machines.access.remote()
                        && destination(app.workspace.host(), local)
                            .is_some_and(|host| target.matches_host(host))
                })
                .cloned()
            else {
                return Continue::Unavailable;
            };

            let active = deck.active(cx);
            let current = active.read(cx);
            if current.input.check_control(&current.overlay).is_err() {
                return Continue::Unavailable;
            }
            view.update(cx, |app, cx| {
                let workspace = &app.workspace;
                if !workspace.catalog().connected() {
                    return Continue::Waiting;
                }

                if let Some(host) = destination(workspace.host(), local)
                    && let Some(process) = target.resolve(host, workspace.catalog())
                    && app.input.check_control(&app.overlay).is_ok()
                    && app.show_handoff_pane(process, cx)
                {
                    activate(app, w, cx);
                    return Continue::Opened;
                }
                Continue::Unavailable
            })
        });

        match status {
            Ok(Continue::Opened) => return Continue::Opened,
            Ok(Continue::Waiting) => waiting = true,
            Ok(Continue::Unavailable) | Err(_) => {}
        }
    }

    if waiting {
        Continue::Waiting
    } else {
        Continue::Unavailable
    }
}

fn feedback(cx: &mut App, message: &'static str) {
    if let Some(window) = front_window(cx) {
        drop(window.update(cx, |deck, _, cx| {
            deck.active(cx)
                .update(cx, |app, cx| app.feedback.show(message, cx));
        }));
    }
}

pub(crate) fn install(cx: &App, incoming: Receiver<Option<PaneHandoff>>, remote_access: bool) {
    let directory = remote_access.then(kade_paths::workspace_dir).flatten();
    if let Some(directory) = directory.clone() {
        cx.spawn(async move |cx| {
            loop {
                let workspace = directory.clone();
                let publisher = cx
                    .background_spawn(async move { LocalPublisher::probe(&workspace) })
                    .await;
                cx.update(|cx| {
                    let current = cx.try_global::<PublishedWorkspace>();
                    if publisher.as_ref() != current.and_then(|current| current.0.as_ref()) {
                        cx.set_global(PublishedWorkspace(publisher));
                        cx.refresh_windows();
                    }
                });
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    cx.spawn(async move |cx| {
        while let Ok(mut target) = incoming.recv().await {
            let mut deadline = Instant::now() + CONTINUE_TIMEOUT;
            loop {
                let publisher = match (&directory, &target) {
                    (Some(workspace), Some(_)) => {
                        let workspace = workspace.clone();
                        cx.background_spawn(async move { LocalPublisher::probe(&workspace) })
                            .await
                    }
                    _ => None,
                };
                let status = cx.update(|cx| {
                    match &target {
                        Some(target) => open(cx, target, publisher.as_ref()),
                        None if cx.windows().is_empty() => Continue::Waiting,
                        None => Continue::Unavailable,
                    }
                });
                match status {
                    Continue::Opened => break,
                    Continue::Waiting if Instant::now() < deadline => {
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                        if let Ok(newer) = incoming.try_recv() {
                            target = newer;
                            deadline = Instant::now() + CONTINUE_TIMEOUT;
                        }
                    }
                    Continue::Waiting | Continue::Unavailable => {
                        let message = if target.is_some() {
                            "Handoff could not open this terminal. Open its machine in Kade and try again."
                        } else {
                            "The pane Handoff is invalid."
                        };
                        cx.update(|cx| feedback(cx, message));
                        break;
                    }
                }
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2_foundation::NSObject;

    const PAYLOAD: &str = concat!(
        "1:5866666666666666666666666666666666666666666666666666666666666666:",
        "00000000000000000000000000000001:",
        "00000000000000000000000000000002:",
        "00000000000000000000000000000003"
    );

    #[test]
    fn pane_handoff_activity_has_only_an_exact_target() {
        let target = PAYLOAD.parse::<PaneHandoff>().unwrap();
        let activity = make_activity(&NSString::from_str(PAYLOAD));
        assert_eq!(activity.activityType().to_string(), PaneHandoff::ACTIVITY);
        assert!(activity.isEligibleForHandoff());
        assert!(!activity.isEligibleForSearch());
        assert!(!activity.isEligibleForPublicIndexing());
        assert!(activity.webpageURL().is_none());
        assert_eq!(activity.userInfo().unwrap().count(), 1);
        assert_eq!(decode(&activity), Some(target));
    }

    #[test]
    fn pane_handoff_appkit_callback_rejects_other_activity_types() {
        let inbox = register().expect("GPUI's AppKit delegate");
        let delegate = AnyClass::get(c"GPUIApplicationDelegate").unwrap();

        #[expect(
            unsafe_code,
            reason = "Create a private instance of GPUI's native delegate"
        )]
        // SAFETY: The delegate is an NSObject subclass and receives no GPUI calls.
        let owner: Retained<AnyObject> = unsafe { msg_send![delegate, new] };
        let restore = RcBlock::new(|_: *const AnyObject| {});
        let deliver = |activity: &NSUserActivity| {
            #[expect(
                unsafe_code,
                reason = "Deliver an in-memory activity through the native selector"
            )]
            // SAFETY: The test owns the objects. The receiver uses only activity.
            let result: Bool = unsafe {
                msg_send![
                    &owner,
                    application: &*NSObject::new(),
                    continueUserActivity: activity,
                    restorationHandler: &*restore
                ]
            };
            result.as_bool()
        };

        let invalid = NSUserActivity::initWithActivityType(
            NSUserActivity::alloc(),
            &NSString::from_str(PaneHandoff::ACTIVITY),
        );
        assert!(deliver(&invalid));
        assert_eq!(inbox.try_recv(), Ok(None));

        let other = NSUserActivity::initWithActivityType(
            NSUserActivity::alloc(),
            ns_string!("dev.kade.other"),
        );
        assert!(!deliver(&other));
        assert!(inbox.is_empty());

        let target = PAYLOAD.parse::<PaneHandoff>().unwrap();
        assert!(deliver(&make_activity(&NSString::from_str(PAYLOAD))));
        assert_eq!(inbox.try_recv(), Ok(Some(target)));
    }
}
