//! Rebind once on the main queue after AppKit finishes changing the view tree.
//! A display can reconnect with the same ID, scale and dimensions.

use super::{
    FrameSource, MacWindow, MacWindowState, is_gpui_window, report_display_change,
    update_window_scale_factor, visibility, window_state_if_set,
};
use gpui::WindowVisibility;
use gpui_platform_apple::display_link::DisplayLinkFrames;
use objc2::{
    MainThreadMarker, Message, class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
};
use objc2_app_kit::{NSApplication, NSView};
use parking_lot::Mutex;
use std::{rc::Rc, sync::atomic::Ordering};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Binding {
    #[default]
    Detached,
    Suspended,
    Queued,
    Ready,
    Closed,
}

impl Binding {
    fn attach(&mut self) {
        if *self == Self::Detached {
            *self = Self::Suspended;
        }
    }

    fn queue(&mut self) -> bool {
        match self {
            Self::Detached | Self::Closed | Self::Queued => false,
            Self::Ready | Self::Suspended => {
                *self = Self::Queued;
                true
            }
        }
    }

    fn complete(&mut self, screen: Option<WindowVisibility>) -> bool {
        if *self != Self::Queued {
            return false;
        }
        if screen != Some(WindowVisibility::Visible) {
            *self = Self::Suspended;
            return false;
        }
        *self = Self::Ready;
        true
    }
}

impl MacWindow {
    /// Recheck every open GPUI window on system wake and mode changes.
    pub(crate) fn displays_changed(marker: MainThreadMarker) {
        for window in NSApplication::sharedApplication(marker).windows().iter() {
            let ptr = Retained::as_ptr(&window).cast_mut().cast();
            // SAFETY: the array retains each NSWindow. Only GPUI classes
            // have the ivar, which can be empty during AppKit teardown.
            let state = unsafe {
                if !is_gpui_window(ptr) {
                    continue;
                }
                window_state_if_set(&window)
            };
            if let Some(state) = state {
                schedule(&state);
            }
        }
    }
}

pub(super) extern "C" fn moved_to_window(this: &AnyObject, _: Sel) {
    // SAFETY: GPUIView is an NSView subclass. AppKit can call this method
    // both before GPUI has installed its state and while it removes the view.
    let (state, owner) = unsafe {
        let _: () = msg_send![super(this, class!(NSView)), viewDidMoveToWindow];
        let Some(state) = window_state_if_set(this) else {
            return;
        };
        let owner: *mut AnyObject = msg_send![this, window];
        (state, owner)
    };

    let mut window = state.lock();
    if window.binding == Binding::Closed {
        return;
    }
    if owner.is_null() {
        window.binding = Binding::Detached;
        window.retire_display_link();
        return;
    }
    window.binding.attach();
    drop(window);
    schedule(&state);
}

pub(super) fn schedule(state: &Rc<Mutex<MacWindowState>>) {
    let mut window = state.lock();
    if window.closed.load(Ordering::Acquire) || !window.binding.queue() {
        return;
    }

    window.retire_display_link();
    let executor = window.foreground_executor.clone();
    let weak = Rc::downgrade(state);
    drop(window);

    executor
        .spawn(async move {
            if let Some(state) = weak.upgrade() {
                recover(&state);
            }
        })
        .detach();
}

fn recover(state: &Rc<Mutex<MacWindowState>>) {
    let mut window = state.lock();
    if window.binding != Binding::Queued || window.closed.load(Ordering::Acquire) {
        return;
    }

    let screen = window.native_window().screen().map(|_| visibility(&window));
    if !window.binding.complete(screen) {
        drop(window);
        report_display_change(state);
        return;
    }

    if let FrameSource::View(frames) = &window.frame_source {
        let frames = frames.clone();
        // SAFETY: an attached GPUIView belongs to a live window. Keep it
        // alive across any AppKit reentry while making the replacement link.
        let view = unsafe { window.native_view.cast::<NSView>().as_ref().retain() };
        drop(window);
        rebuild(&frames, &view);
        window = state.lock();
        if !window.can_run_display_link() {
            return;
        }
    }

    window.needs_presentation = true;
    window.start_display_link();
    drop(window);

    update_window_scale_factor(state);
    report_display_change(state);
}

/// AppKit can leave an unpaused link attached to a discarded display when
/// the replacement keeps its ID. A new link targets the view's live screen.
fn rebuild(frames: &DisplayLinkFrames, view: &NSView) {
    let create = |target: &AnyObject, selector| {
        // SAFETY: DisplayLink supplies a target implementing this selector.
        unsafe { view.displayLinkWithTarget_selector(target, selector) }
    };
    frames.rebuild(create);
    #[cfg(feature = "presentation-trace")]
    frames.observe_refreshes(create);
}

#[cfg(test)]
mod tests {
    use super::{Binding, WindowVisibility};

    #[test]
    fn wake_without_a_screen_waits_for_reconnection() {
        let mut binding = Binding::Ready;
        for screen in [None, Some(WindowVisibility::Hidden)] {
            assert!(binding.queue());
            assert!(!binding.complete(screen));
            assert_eq!(binding, Binding::Suspended);
        }

        assert!(binding.queue());
        assert!(binding.complete(Some(WindowVisibility::Visible)));
        assert_eq!(binding, Binding::Ready);
    }

    #[test]
    fn scale_mode_and_wake_notifications_use_the_final_display() {
        let mut binding = Binding::Ready;
        assert!(binding.queue());
        assert!(!binding.queue());
        assert!(!binding.queue());
        assert!(binding.complete(Some(WindowVisibility::Visible)));
        assert!(!binding.complete(Some(WindowVisibility::Visible)));
        assert!(binding.queue(), "the same display ID can reconnect again");
    }

    #[test]
    fn a_reparented_view_requires_a_live_owner_and_a_fresh_link() {
        let mut binding = Binding::default();
        assert!(!binding.queue());
        binding.attach();
        assert!(binding.queue());
        binding = Binding::Detached;
        assert!(!binding.complete(Some(WindowVisibility::Visible)));

        binding.attach();
        assert!(binding.queue());
        assert!(binding.complete(Some(WindowVisibility::Visible)));

        binding = Binding::Closed;
        binding.attach();
        assert!(!binding.queue());
        assert!(!binding.complete(Some(WindowVisibility::Visible)));
    }
}
