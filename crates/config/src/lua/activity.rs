//! Activity indicators and notification policy.

use kade_protocol::terminal::Activity;

use crate::Workspace;

/// Non-idle states that can have a visible indicator.
pub const INDICATOR_STATES: [Activity; 4] = [
    Activity::Working,
    Activity::Done,
    Activity::Blocked,
    Activity::Error,
];

/// Key for a notification sent directly by a terminal program.
pub const TERMINAL_NOTIFICATION: &str = "notification";

/// Get the lowercase name used in Lua tables.
#[must_use]
pub const fn state_name(activity: Activity) -> &'static str {
    match activity {
        Activity::Idle => "idle",
        Activity::Working => "working",
        Activity::Done => "done",
        Activity::Blocked => "blocked",
        Activity::Error => "error",
    }
}

pub(super) fn indicator_states() -> impl Iterator<Item = &'static str> {
    INDICATOR_STATES.into_iter().map(state_name)
}

/// List activity keys and the terminal notification key.
pub fn notification_states() -> impl Iterator<Item = &'static str> {
    indicator_states().chain([TERMINAL_NOTIFICATION])
}

impl Workspace {
    /// Check the visibility override. Idle is always hidden.
    #[must_use]
    pub fn activity_indicator_visible(&self, activity: Activity) -> bool {
        activity != Activity::Idle
            && self
                .activity_indicators
                .get(state_name(activity))
                .copied()
                .unwrap_or(true)
    }

    /// Check whether the user enabled animation for this state.
    #[must_use]
    pub fn activity_indicator_animated(&self, activity: Activity) -> bool {
        self.activity_animations
            .get(state_name(activity))
            .copied()
            .unwrap_or(false)
    }

    /// Select the program states that count when the Mac Dock badge is enabled.
    #[must_use]
    pub fn counts_toward_badge(&self, activity: Activity) -> bool {
        self.badge_states
            .get(state_name(activity))
            .copied()
            .unwrap_or(matches!(activity, Activity::Blocked | Activity::Error))
    }

    /// Read a notification override. By default, only the working state is silent.
    #[must_use]
    pub fn notification_enabled(&self, state: &str) -> bool {
        self.notification_states
            .get(state)
            .copied()
            .unwrap_or_else(|| state != state_name(Activity::Working))
    }
}
