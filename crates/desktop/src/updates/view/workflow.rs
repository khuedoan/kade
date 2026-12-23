//! Run update checks and apply the exact change the user confirms.

use super::{NOTIFICATION_TAG, Updates};
use crate::updates::Channel;
use crate::updates::installation::{ChannelRelease, Check, Delivery, Offer, Package};
use crate::updates::preferences::Preferences;
use gpui::{
    App, AppContext as _, ClipboardItem, Context, PromptButton, PromptLevel, SystemNotification,
    Window,
};
use std::mem;
use std::time::Duration;

pub(super) const DAILY: Duration = Duration::from_hours(24);

#[derive(Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    Checking,
    Checked(Box<Check>),
    Confirming,
    Applying,
    Failed(String),
}

impl Phase {
    pub(super) const fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Confirming | Self::Applying)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckReason {
    Manual,
    Daily,
    Local,
}

#[derive(Clone, Copy)]
pub(super) enum Input {
    Channel(Channel),
    Check,
    Daily,
    CopyCliPath,
    Confirm(Selection),
    InstallationGuide,
}

#[derive(Clone, Copy)]
pub(super) enum Selection {
    Enable,
    Update,
    Rollback,
}

enum Approval {
    Enable(Package),
    Switch(Offer),
}

impl Updates {
    pub(super) fn schedule(&mut self, cx: &Context<Self>) {
        self.timer = self.daily_checks_enabled().then(|| {
            let executor = cx.background_executor().clone();
            cx.spawn(async move |updates, cx| {
                loop {
                    executor.timer(DAILY).await;
                    if updates
                        .update(cx, |updates, cx| updates.check(CheckReason::Daily, cx))
                        .is_err()
                    {
                        return;
                    }
                }
            })
        });
    }

    pub(super) fn open(&mut self, cx: &mut Context<Self>) {
        if self.opens_with_local_status() {
            if matches!(self.phase, Phase::Idle | Phase::Failed(_)) {
                self.check(CheckReason::Local, cx);
            }
        } else {
            self.check(CheckReason::Manual, cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let reason = if self.opens_with_local_status() {
            CheckReason::Local
        } else {
            CheckReason::Manual
        };
        self.check(reason, cx);
    }

    pub(super) fn check(&mut self, reason: CheckReason, cx: &mut Context<Self>) {
        let Ok(Delivery::Installed(installation)) = &self.installation else {
            return;
        };
        if self.phase.busy() {
            return;
        }

        let installation = installation.clone();
        let channel = self.preferences.channel;
        self.phase = Phase::Checking;
        cx.notify();
        let check = cx.background_spawn(async move {
            if reason == CheckReason::Local {
                installation.local_status()
            } else {
                installation.check(channel)
            }
        });
        cx.spawn(async move |updates, cx| {
            let checked = check.await;
            drop(updates.update(cx, |updates, cx| {
                updates.phase = match checked {
                    Ok(check) => {
                        if reason == CheckReason::Daily {
                            updates.announce(&check, cx);
                        }
                        Phase::Checked(Box::new(check))
                    }
                    Err(error) => Phase::Failed(format!("Cannot check for updates. {error:#}")),
                };
                cx.notify();
            }));
        })
        .detach();
    }

    fn announce(&mut self, check: &Check, cx: &App) {
        let Ok(ChannelRelease::Available(offer)) = &check.channel else {
            self.clear_announcement(cx);
            return;
        };
        if self.announced.as_ref() == Some(offer) {
            return;
        }
        cx.show_system_notification(SystemNotification {
            tag: NOTIFICATION_TAG.into(),
            title: "Kade update available".into(),
            body: "Open Desktop updates to review the release.".into(),
            actions: Vec::new(),
        });
        self.announced = Some(offer.clone());
    }

    fn clear_announcement(&mut self, cx: &App) {
        if self.announced.take().is_some() {
            cx.dismiss_system_notification(NOTIFICATION_TAG).detach();
        }
    }

    fn save(&mut self, next: Preferences, cx: &mut Context<Self>) {
        let saved = self
            .directory
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|dir| next.save(dir).map_err(|error| format!("{error:#}")));
        match saved {
            Ok(()) => {
                self.preference_error = None;
                let daily_changed = next.daily != self.preferences.daily;
                self.preferences = next;
                self.notice = None;
                self.clear_announcement(cx);
                if daily_changed {
                    self.schedule(cx);
                }
                self.refresh(cx);
            }
            Err(error) => {
                self.preference_error = Some(format!("Cannot save update preferences. {error}"));
            }
        }
        cx.notify();
    }

    pub(super) fn input(&mut self, input: Input, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase.busy() {
            return;
        }
        match input {
            Input::Check => {
                self.notice = None;
                self.check(CheckReason::Manual, cx);
            }
            Input::Channel(channel) => self.save(
                Preferences {
                    channel,
                    ..self.preferences
                },
                cx,
            ),
            Input::Daily => self.save(
                Preferences {
                    daily: !self.preferences.daily,
                    ..self.preferences
                },
                cx,
            ),
            Input::Confirm(selection) => self.confirm(selection, window, cx),
            Input::CopyCliPath => {
                let Ok(Delivery::Installed(installation)) = &self.installation else {
                    return;
                };
                self.notice = Some(installation.cli_path().to_str().map_or_else(
                    || "Cannot copy this path as text.".to_owned(),
                    |path| {
                        cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
                        "Copied the CLI path.".to_owned()
                    },
                ));
                cx.notify();
            }
            Input::InstallationGuide => cx.open_url(
                "https://github.com/khuedoan/kade/blob/master/docs/reference/installation.md",
            ),
        }
    }

    fn confirm(&mut self, selection: Selection, window: &mut Window, cx: &mut Context<Self>) {
        let (approval, label) = match (selection, &self.phase, &self.installation) {
            (Selection::Enable, Phase::Idle, Ok(Delivery::Package(package))) => {
                (Approval::Enable(package.clone()), "Enable updates")
            }
            (Selection::Update, Phase::Checked(check), _) => {
                let Ok(ChannelRelease::Available(offer)) = &check.channel else {
                    return;
                };
                (Approval::Switch(offer.clone()), "Install update")
            }
            (Selection::Rollback, Phase::Checked(check), _) => {
                let Ok(Some(offer)) = &check.rollback else {
                    return;
                };
                (Approval::Switch(offer.clone()), "Restore previous release")
            }
            _ => return,
        };
        let details = match &approval {
            Approval::Enable(package) => package.review(),
            Approval::Switch(offer) => format!(
                "{}\n\nQuit and reopen Kade to use the selected desktop and CLI.",
                offer.review(),
            ),
        };
        let previous = mem::replace(&mut self.phase, Phase::Confirming);
        cx.notify();
        let prompt = window.prompt(
            PromptLevel::Info,
            label,
            Some(&details),
            &[PromptButton::ok(label), PromptButton::cancel("Cancel")],
            cx,
        );
        let window = window.window_handle();
        cx.spawn(async move |updates, cx| {
            let accepted = prompt.await == Ok(0);
            drop(updates.update(cx, |updates, cx| {
                updates.phase = previous;
                if accepted && cx.windows().contains(&window) {
                    match approval {
                        Approval::Enable(package) => updates.enable(package, cx),
                        Approval::Switch(offer) => updates.apply(offer, cx),
                    }
                }
                cx.notify();
            }));
        })
        .detach();
    }

    fn enable(&mut self, package: Package, cx: &Context<Self>) {
        self.phase = Phase::Applying;
        self.notice = None;
        let worker = cx.background_spawn(async move { package.enable() });
        cx.spawn(async move |updates, cx| {
            let result = worker.await;
            drop(updates.update(cx, |updates, cx| {
                updates.phase = Phase::Idle;
                match result {
                    Ok(installation) => {
                        updates.installation = Ok(Delivery::Installed(installation));
                        updates.schedule(cx);
                        updates.check(CheckReason::Manual, cx);
                    }
                    Err(error) => {
                        updates.notice = Some(format!("Cannot enable updates. {error:#}"));
                    }
                }
                cx.notify();
            }));
        })
        .detach();
    }

    fn apply(&mut self, offer: Offer, cx: &Context<Self>) {
        let Ok(Delivery::Installed(installation)) = &self.installation else {
            return;
        };
        let installation = installation.clone();
        self.phase = Phase::Applying;
        self.notice = None;
        let worker = cx.background_spawn(async move { installation.apply(&offer) });
        cx.spawn(async move |updates, cx| {
            let changed = worker.await;
            drop(updates.update(cx, |updates, cx| {
                updates.phase = Phase::Idle;
                updates.notice = Some(match changed {
                    Ok(release) => {
                        updates.clear_announcement(cx);
                        format!("Selected {release} for the desktop and CLI.")
                    }
                    Err(error) => format!("Cannot change the installed release. {error:#}"),
                });
                updates.refresh(cx);
                cx.notify();
            }));
        })
        .detach();
    }
}
