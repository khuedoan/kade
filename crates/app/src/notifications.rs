use super::window::Desktop;
use crate::hosts::{HostDeck, activate};
use crate::settings::Settings;
use crate::workspace::WorkspaceView;
use gpui::{App, Context, Entity, SharedString, SystemNotification};
use kade_client::host::HostActivity;
use kade_config::activity::{self, TERMINAL_NOTIFICATION};
use kade_protocol::api::activity::{HostNotice, PaneActivity};
use kade_protocol::terminal::Activity;
use kade_protocol::{ProcessRef, terminal};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const TAG: &str = "kade-program:";
const NOTIFICATION_INTERVAL: Duration = Duration::from_secs(10);

fn notification_body(text: &str) -> SharedString {
    if cfg!(target_os = "macos") {
        return text.to_owned().into();
    }

    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .into()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Cooldown {
    Host,
    Blocked(ProcessRef),
    Error(ProcessRef),
}

impl Cooldown {
    const fn for_program(row: &PaneActivity) -> Self {
        match row.activity {
            Activity::Blocked => Self::Blocked(row.address),
            Activity::Error => Self::Error(row.address),
            Activity::Idle | Activity::Done | Activity::Working => Self::Host,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ProgramNotices {
    // The notification center can keep alerts after GPUI reuses a window and pane number.
    target: Uuid,
    cooldowns: HashMap<Cooldown, Instant>,
}

impl ProgramNotices {
    pub(crate) fn new() -> Self {
        Self {
            target: Uuid::new_v4(),
            cooldowns: HashMap::new(),
        }
    }

    fn ready(&self, key: Cooldown, now: Instant) -> bool {
        self.cooldowns.get(&key).is_none_or(|&end| now >= end)
    }

    fn record(&mut self, key: Cooldown, now: Instant) {
        self.cooldowns.retain(|_, end| *end > now);
        let end = now + NOTIFICATION_INTERVAL;
        self.cooldowns.insert(Cooldown::Host, end);
        if key != Cooldown::Host {
            self.cooldowns.insert(key, end);
        }
    }

    fn hosted_tag(&self, pane: &str, address: ProcessRef) -> String {
        format!("{TAG}{}:{pane}:{address}", self.target)
    }
}

impl Desktop {
    fn notifications_allowed(&self, cx: &Context<Self>) -> bool {
        self.client_control.owns_host_events()
            && self.workspace.notifications_enabled(&self.settings)
            && !self.machines.host_in_foreground(&self.workspace, cx)
    }

    fn post_notice(
        &mut self,
        state: &str,
        cooldown: Cooldown,
        tag: String,
        title: String,
        body: &str,
        cx: &Context<Self>,
    ) {
        let notification = SystemNotification {
            tag: tag.into(),
            title: title.into(),
            body: notification_body(body),
            actions: Vec::new(),
        };

        debug_assert!(
            self.settings.config.workspace.notification_enabled(state),
            "disabled notifications must be filtered before posting"
        );

        #[cfg(target_os = "linux")]
        {
            use gpui_platform_linux::NotificationSound;

            let sound = match self
                .settings
                .config
                .workspace
                .notification_sounds
                .get(state)
            {
                Some(true) => NotificationSound::Theme,
                Some(false) => NotificationSound::Silent,
                None => NotificationSound::Default,
            };
            gpui_platform_linux::show_system_notification(cx, notification, sound);
        }
        #[cfg(not(target_os = "linux"))]
        cx.show_system_notification(notification);

        self.program_notices
            .record(cooldown, cx.background_executor().now());
    }

    pub(crate) fn show_host_terminal_notice(&mut self, event: &HostNotice, cx: &Context<Self>) {
        if self.notifications_allowed(cx)
            && self
                .program_notices
                .ready(Cooldown::Host, cx.background_executor().now())
            && self
                .settings
                .config
                .workspace
                .notification_enabled(TERMINAL_NOTIFICATION)
            && !self.workspace.block_muted(event.address.block)
            && self.workspace.catalog().process(&event.pane) == Some(event.address)
            && let Some(pane) = self.workspace.catalog().pane(&event.pane)
        {
            let tag = self.program_notices.hosted_tag(&event.pane, event.address);
            let title = self
                .workspace
                .notice_title(pane.label(), event.notice.title.as_deref());
            self.post_notice(
                TERMINAL_NOTIFICATION,
                Cooldown::Host,
                tag,
                title,
                event.notice.body.as_deref().unwrap_or_default(),
                cx,
            );
        }
    }

    pub(crate) fn show_host_program_notice(&mut self, rows: &HostActivity, cx: &Context<Self>) {
        if !self.notifications_allowed(cx) {
            return;
        }
        let now = cx.background_executor().now();
        for (row, fallback_summary) in self.workspace.changed_programs(&self.settings, rows) {
            let cooldown = Cooldown::for_program(row);
            if !self.program_notices.ready(cooldown, now) {
                continue;
            }
            let summary =
                terminal::display_title(&row.summary).unwrap_or_else(|| fallback_summary.into());
            self.post_notice(
                activity::state_name(row.activity),
                cooldown,
                self.program_notices.hosted_tag(&row.pane, row.address),
                self.workspace.notice_title(&row.title, None),
                &summary,
                cx,
            );
        }
    }
}

impl WorkspaceView {
    fn notifications_enabled(&self, settings: &Settings) -> bool {
        settings
            .config
            .workspace
            .program_notifications
            .unwrap_or_else(|| self.preferences().program_notifications)
    }

    fn shows_process(&self, address: ProcessRef) -> bool {
        let catalog = self.catalog();
        self.active_tab_in_scope()
            && catalog.process_name(address).is_some()
            && catalog.visible_viewers().iter().any(|id| {
                self.layout().contains(*id)
                    && self.panes().get(id).and_then(|pane| pane.process) == Some(address)
            })
    }

    fn notice_title(&self, pane: &str, detail: Option<&str>) -> String {
        let host =
            terminal::display_title(&self.host_display_name()).unwrap_or_else(|| "Host".into());
        let pane = terminal::display_title(pane).unwrap_or_else(|| "Terminal".into());
        let mut title = format!("{host} · {pane}");
        if let Some(detail) = detail {
            title.push_str(" · ");
            title.push_str(detail);
        }
        title
    }

    fn changed_programs<'a>(
        &self,
        settings: &Settings,
        rows: &'a HostActivity,
    ) -> Vec<(&'a PaneActivity, &'static str)> {
        let mut eligible: Vec<_> = rows
            .reports()
            .filter(|entry| entry.changed.is_some())
            .map(|entry| &entry.row)
            .filter(|row| !self.block_muted(row.address.block))
            .filter(|row| {
                settings
                    .config
                    .workspace
                    .notification_enabled(activity::state_name(row.activity))
            })
            .filter(|row| {
                self.host_activity().get(&row.pane).is_none_or(|prior| {
                    prior.address != row.address || prior.activity != row.activity
                })
            })
            .filter(|row| self.catalog().process(&row.pane) == Some(row.address))
            .filter_map(|row| Some((row, fallback_summary(row.activity)?)))
            .collect();
        eligible.sort_by_key(|(row, _)| Reverse(row.activity));
        eligible
    }
}

const fn fallback_summary(activity: Activity) -> Option<&'static str> {
    match activity {
        Activity::Blocked => Some("Program needs attention"),
        Activity::Error => Some("Program reported an error"),
        Activity::Done => Some("Program finished"),
        Activity::Working => Some("Program started"),
        Activity::Idle => None,
    }
}

pub(crate) fn open(tag: &str, cx: &mut App) {
    let Some((owner, address)) = notification_target(tag, cx) else {
        return;
    };
    if let Some(view) = preferred_view(&owner.read(cx).workspace, address, cx)
        && view != owner
        && reveal(&view, address, cx)
    {
        return;
    }
    reveal(&owner, address, cx);
}

fn notification_target(tag: &str, cx: &App) -> Option<(Entity<Desktop>, ProcessRef)> {
    let (id, target) = tag.strip_prefix(TAG)?.split_once(':')?;
    let id = Uuid::parse_str(id).ok()?;
    let (pane, _) = target.split_once(':')?;
    let owner = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<HostDeck>()?.read(cx).ok())
        .flat_map(|deck| deck.machines(cx))
        .find(|view| {
            let app = view.read(cx);
            app.client_control.owns_host_events() && app.program_notices.target == id
        })?;
    let app = owner.read(cx);
    let address = app.workspace.catalog().process(pane)?;
    (app.workspace.notifications_enabled(&app.settings)
        && app.program_notices.hosted_tag(pane, address) == tag)
        .then(|| (owner.clone(), address))
}

fn preferred_view(owner: &WorkspaceView, address: ProcessRef, cx: &App) -> Option<Entity<Desktop>> {
    let feed = owner.feed()?;
    let tab = owner.catalog().owner(address.block)?.id;
    let stack = cx.window_stack().unwrap_or_default();
    let active = cx.active_window();

    cx.windows()
        .into_iter()
        .filter_map(|window| {
            let view = window.downcast::<HostDeck>()?.read(cx).ok()?.active(cx);
            let workspace = &view.read(cx).workspace;
            if workspace.feed() != Some(feed) {
                return None;
            }
            let showing = workspace.tabs().current().id == tab && workspace.shows_process(address);
            let position = stack
                .iter()
                .position(|handle| *handle == window)
                .unwrap_or(usize::MAX);
            let selected = workspace.is_selected_view();
            let rank = (!showing, Some(window) != active, position, !selected);
            Some((rank, view))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, view)| view)
}

fn reveal(view: &Entity<Desktop>, address: ProcessRef, cx: &mut App) -> bool {
    let Some(window) = view.read(cx).machines.host_window(cx) else {
        return false;
    };
    window
        .update(cx, |_, w, cx| {
            view.update(cx, |app, cx| {
                if app.focus_reported_pane(address, w, cx).is_err() {
                    return false;
                }
                activate(app, w, cx);
                true
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use crate::session::scene_process;

    #[test]
    fn reusing_a_pane_number_after_restart_does_not_reuse_its_notification_tags() {
        let before = super::ProgramNotices::new();
        let after = super::ProgramNotices::new();

        let process = scene_process("shell");
        let first = before.hosted_tag("shell", process);
        assert_eq!(first, before.hosted_tag("shell", process));
        assert_ne!(first, before.hosted_tag("other", process));
        assert_ne!(first, after.hosted_tag("shell", process));
    }

    #[test]
    fn a_replacement_process_cannot_receive_an_old_notification() {
        use kade_protocol::terminal::Address;
        let notices = super::ProgramNotices::new();
        let mut process = Address::decode(&[1; 48]).unwrap();
        let tag = notices.hosted_tag("shell", process);
        process.process = Address::decode(&[2; 48]).unwrap().process;
        assert_ne!(tag, notices.hosted_tag("shell", process));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_notifications_keep_plain_text() {
        let text = "Build <atlas> & run tests";
        assert_eq!(super::notification_body(text).as_str(), text);
    }
}
