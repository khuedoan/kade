use crate::blocks::terminal::pane::Pane;
use crate::components::chrome::ActivityIndicator;
use crate::settings::Settings;
use crate::theme::Ui;
use kade_client::terminal::ScreenStatus as Status;
use kade_config::Workspace;
use kade_protocol::terminal::Activity;

fn activity_indicator(
    settings: &Workspace,
    ui: Ui,
    activity: Activity,
) -> Option<ActivityIndicator> {
    if !settings.activity_indicator_visible(activity) {
        return None;
    }

    Some(ActivityIndicator {
        color: match activity {
            Activity::Idle => return None,
            Activity::Done => ui.success,
            Activity::Working => ui.accent,
            Activity::Error => ui.error,
            Activity::Blocked => ui.warning,
        },
        animated: settings.activity_indicator_animated(activity),
    })
}

impl Pane {
    pub(crate) fn indicator(
        &self,
        ui: Ui,
        settings: &Workspace,
        muted: bool,
    ) -> Option<ActivityIndicator> {
        let color = match self.status {
            Status::Disconnected | Status::Closed(_) => ui.error,
            Status::Connecting if self.connection_delay().is_some() => return None,
            Status::Connecting => ui.muted,
            Status::Backpressure => ui.warning,
            Status::Dormant => return None,
            Status::Live if muted => return None,
            Status::Live => return activity_indicator(settings, ui, self.activity()),
        };

        Some(ActivityIndicator {
            color,
            animated: false,
        })
    }
}

impl Settings {
    pub(crate) fn tab_activity_indicator(
        &self,
        ui: Ui,
        activity: Activity,
    ) -> Option<ActivityIndicator> {
        let settings = &self.config.workspace;
        if !settings.tab_indicators {
            return None;
        }

        activity_indicator(settings, ui, activity)
    }
}
